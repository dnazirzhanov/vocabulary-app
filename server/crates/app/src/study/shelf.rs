//! Every deck a learner studies, with where they stand in each: one trip, whatever the number of
//! decks. Home, «Мои колоды», «Прогресс», a deck's page, the pace and the start of a lesson are
//! all read from it.

use super::pace;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use slovar_core::days;
use slovar_core::pace::{Day, DayPlan, deadline_share, plan_day, ramp_week};
use slovar_kit::auth::User;
use slovar_kit::{At, Db, Error, Result, Settings, record, together};
use std::collections::HashMap;
use uuid::Uuid;

/// The decks `$1` may study: the course's levels (when `$2`, the course is theirs), their own in
/// any state, and those given to their groups. `d` is the deck.
///
/// Their ids first, each found by an index, then the decks: said as one condition with OR, it made
/// the database look through everyone's decks.
macro_rules! studied {
    () => {
        "d.id = ANY(ARRAY(
            SELECT id FROM decks WHERE owner_id = $1
            UNION SELECT id FROM decks WHERE $2 AND owner_id IS NULL AND kind = 'course' AND status = 'published'
            UNION SELECT g.id FROM group_members m JOIN deck_assignments a ON a.group_id = m.group_id
                JOIN decks g ON g.id = a.deck_id
                WHERE m.user_id = $1 AND a.removed_at IS NULL AND g.status = 'published' AND g.kind <> 'course'))"
    };
}
pub(crate) use studied;

/// An attempt that introduced a word: the old introduce step, or a new card's first rating.
macro_rules! introduction {
    () => {
        "(r.exercise_type = 'introduce' OR (r.exercise_type = 'card' AND NOT r.was_review AND r.points > 0))"
    };
}
pub(crate) use introduction;

const COURSE_LANGUAGE: &str = "ru";

/// The course is written in Russian only, so it is for those studying in Russian (ADR 0055); an
/// account not asked yet reads as Russian. Hiding the course (ADR 0093) hides it everywhere.
pub fn course_open(settings: &Settings, user: &User) -> bool {
    settings.course_decks && user.language.as_deref().is_none_or(|language| language == COURSE_LANGUAGE)
}

record! {
    /// A deck and the learner's counts on it.
    pub struct Row {
        pub id: String,
        pub title: String,
        pub description: String,
        pub level: Option<String>,
        pub level_order: i32,
        pub kind: String,
        pub status: String,
        pub owner_id: Option<Uuid>,
        pub goal_words: Option<i32>,
        pub goal_coverage_percent: Option<i32>,
        pub reading_ref: Option<String>,
        pub created_at: At,
        pub words: i64,
        pub met: i64,
        pub due: i64,
        /// Of those due, the ones still in short learning steps.
        pub learning: i64,
        pub next_due_at: Option<At>,
        /// Recalled in a later review.
        pub learned: i64,
        /// Remembered three weeks or more.
        pub known: i64,
        pub last_seen_at: Option<At>,
    }
}

impl Row {
    pub fn is_course(&self) -> bool {
        self.kind == "course"
    }

    pub fn left(&self) -> i64 {
        self.words - self.met
    }

    /// The course's published levels, for one whose course is open.
    fn is_level(&self) -> bool {
        self.is_course() && self.status == "published"
    }
}

record! {
    /// A deck given to one of my groups; the group that gave it first names it.
    pub struct Given {
        pub deck_id: String,
        pub group_name: String,
        /// `None` once the author left the group or deleted their account.
        pub author: Option<String>,
        /// The earliest «Выучить к» among my groups.
        pub due_on: Option<Date>,
    }
}

record! {
    /// What the learner set for one deck.
    pub struct Pace {
        deck_id: String,
        pub daily_new: Option<i16>,
        pub extra_day: Option<Date>,
        pub extra_words: Option<i16>,
    }
}

/// Decks given to my groups, oldest given first.
pub async fn given(db: &Db, settings: &Settings, user: &User) -> Result<Vec<Given>> {
    db.all(GIVEN, &[&user.id, &course_open(settings, user)]).await
}

pub async fn paces(db: &Db, user: &User) -> Result<HashMap<String, Pace>> {
    const SQL: &str = "SELECT deck_id, daily_new, extra_day, extra_words FROM deck_paces WHERE user_id = $1";
    let paces = db.all::<Pace>(SQL, &[&user.id]).await?;
    Ok(paces.into_iter().map(|pace| (pace.deck_id.clone(), pace)).collect())
}

pub struct Shelf {
    /// The course's levels in order, then everything else.
    pub decks: Vec<Row>,
    /// Oldest given first.
    pub given: Vec<Given>,
    paces: HashMap<String, Pace>,
    /// New words met today, by deck; the course's levels together under `course`.
    introduced: HashMap<String, i64>,
    /// Reviews due now, in any deck.
    pub due: i64,
    course_target: i64,
    ramp: (bool, Option<Date>),
    today: Date,
}

impl Shelf {
    pub async fn load(db: &Db, settings: &Settings, user: &User, now: Timestamp, zone: &TimeZone) -> Result<Self> {
        let open = course_open(settings, user);
        let today = days::local_date(now, zone);
        let (start, end) = days::day_bounds(today, zone);
        let (now, start, end) = (At(now), At(start), At(end));
        let (decks, given, paces, introduced, due) = together!(
            db.all::<Row>(DECKS, &[&user.id, &open, &now]),
            given(db, settings, user),
            paces(db, user),
            db.rows(INTRODUCED, &[&user.id, &start, &end]),
            due_count(db, user, now),
        )?;
        Ok(Self {
            decks,
            given,
            paces,
            introduced: introduced.iter().map(|row| Ok((row.try_get(0)?, row.try_get(1)?))).collect::<Result<_>>()?,
            due,
            course_target: pace::target_of(user),
            ramp: (user.ramp_enabled, user.onboarded_at.map(|at| days::local_date(at, zone))),
            today,
        })
    }

    pub fn deck(&self, id: &str) -> Result<&Row> {
        self.decks.iter().find(|deck| deck.id == id).ok_or_else(deck_not_found)
    }

    pub fn given(&self, id: &str) -> Option<&Given> {
        self.given.iter().find(|given| given.deck_id == id)
    }

    pub fn levels(&self) -> impl Iterator<Item = &Row> {
        self.decks.iter().filter(|deck| deck.is_level())
    }

    /// The level the learner is on: the first with words still to meet, the last once all are met.
    pub fn current_level(&self) -> Option<&Row> {
        self.levels().find(|deck| deck.left() > 0).or_else(|| self.levels().last())
    }

    /// A later level waits until the one before is done (ADR 0014), unless my group was given it.
    pub fn locked(&self, deck: &Row) -> bool {
        let later = |current: &Row| (deck.level_order, &deck.id) > (current.level_order, &current.id);
        deck.is_level() && self.given(&deck.id).is_none() && self.current_level().is_some_and(later)
    }

    /// Today in one deck (ADR 0028): new words met in it against its pace, the deadline's share
    /// and today's extra words. The course's levels share one pace.
    pub fn plan(&self, deck: &Row) -> DayPlan {
        let own = self.paces.get(&deck.id);
        let new_today = self.introduced.get(if deck.is_course() { "course" } else { &deck.id }).copied().unwrap_or(0);
        let deadline = self.given(&deck.id).and_then(|given| given.due_on);
        let target =
            own.filter(|_| !deck.is_course()).and_then(|pace| pace.daily_new).map_or(self.course_target, i64::from);
        let ramp = if deck.is_course() { ramp_week(target, self.ramp.0, self.ramp.1, self.today) } else { None };
        plan_day(Day {
            target,
            ramp_week: ramp,
            new_today,
            due: self.due,
            deadline,
            share: deadline.map_or(0, |due_on| deadline_share(deck.left() + new_today, self.today, due_on)),
            extra: own
                .filter(|pace| pace.extra_day == Some(self.today))
                .and_then(|pace| pace.extra_words)
                .unwrap_or(0)
                .into(),
        })
    }

    /// New words opening it would bring today.
    pub fn new_today(&self, deck: &Row) -> i64 {
        self.plan(deck).allowance().min(deck.left())
    }
}

pub fn deck_not_found() -> Error {
    Error::missing("deck_not_found", "Deck not found")
}

record! {
    /// A deck, when all that matters is that I may study it.
    pub struct Visible { pub id: String, pub kind: String, pub title: String, pub owner_id: Option<Uuid> }
}

/// A deck I may study or browse, or «not found».
pub async fn visible(db: &Db, settings: &Settings, user: &User, id: &str) -> Result<Visible> {
    const SQL: &str = concat!("SELECT id, kind, title, owner_id FROM decks d WHERE d.id = $3 AND ", studied!());
    db.first(SQL, &[&user.id, &course_open(settings, user), &id]).await?.ok_or_else(deck_not_found)
}

/// Reviews of every deck count: an earlier level's are just as due.
pub async fn due_count(db: &Db, user: &User, now: At) -> Result<i64> {
    db.value("SELECT count(*) FROM user_word_progress WHERE user_id = $1 AND due_at <= $2", &[&user.id, &now]).await
}

/// New words still to meet in every deck I study; a word in two decks counts once (ADR 0022).
pub async fn words_left(db: &Db, settings: &Settings, user: &User) -> Result<i64> {
    const SQL: &str = concat!(
        "SELECT count(DISTINCT w.word_id) FROM decks d JOIN deck_words w ON w.deck_id = d.id
        WHERE NOT EXISTS (SELECT 1 FROM user_word_progress p WHERE p.user_id = $1 AND p.word_id = w.word_id) AND ",
        studied!()
    );
    db.value(SQL, &[&user.id, &course_open(settings, user)]).await
}

const DECKS: &str = concat!(
    "SELECT d.id, d.title, d.description, d.level, d.level_order, d.kind, d.status, d.owner_id, d.goal_words,
        d.goal_coverage_percent, d.reading_ref, d.created_at, c.*
    FROM decks d CROSS JOIN LATERAL (
        SELECT count(*) AS words, count(p.word_id) AS met,
            count(*) FILTER (WHERE p.due_at <= $3) AS due,
            count(*) FILTER (WHERE p.due_at <= $3 AND p.fsrs_state IN (1, 3)) AS learning,
            min(p.due_at) FILTER (WHERE p.due_at > $3) AS next_due_at,
            count(p.first_recalled_at) AS learned,
            count(*) FILTER (WHERE p.fsrs_state = 2 AND p.stability >= 21) AS known,
            max(p.last_seen_at) AS last_seen_at
        FROM deck_words w LEFT JOIN user_word_progress p ON p.word_id = w.word_id AND p.user_id = $1
        WHERE w.deck_id = d.id) c
    WHERE ",
    studied!(),
    " ORDER BY d.kind <> 'course', d.level_order, d.id"
);

const GIVEN: &str = "
    SELECT deck_id, group_name, author, due_on FROM (
        SELECT DISTINCT ON (d.id) d.id AS deck_id, g.name AS group_name, u.name AS author, a.assigned_at,
            min(a.due_on) OVER (PARTITION BY d.id) AS due_on
        FROM group_members m
        JOIN deck_assignments a ON a.group_id = m.group_id AND a.removed_at IS NULL
        JOIN decks d ON d.id = a.deck_id AND d.status = 'published' AND (d.kind <> 'course' OR $2)
        JOIN groups g ON g.id = a.group_id
        LEFT JOIN group_members w ON w.group_id = g.id AND w.user_id = d.owner_id
        LEFT JOIN users u ON u.id = w.user_id
        WHERE m.user_id = $1
        ORDER BY d.id, a.assigned_at) first
    ORDER BY assigned_at, deck_id";

const INTRODUCED: &str = concat!(
    "SELECT CASE WHEN d.kind = 'course' THEN 'course' ELSE d.id END, count(*)
    FROM review_attempts r JOIN learning_sessions s ON s.id = r.session_id JOIN decks d ON d.id = s.deck_id
    WHERE r.user_id = $1 AND r.answered_at >= $2 AND r.answered_at < $3 AND ",
    introduction!(),
    " GROUP BY 1"
);
