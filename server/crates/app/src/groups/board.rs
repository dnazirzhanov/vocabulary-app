//! A group's report (ADR 0039): for each member the promise this week and this month, today, and
//! the words known. A list of friends, me first and then by name, never an order of merit. The
//! days are the group's, in its time zone.

use super::tests::{self, LatestTest};
use super::{GroupOut, Mine, membership, mine_columns};
use crate::promise;
use crate::tasks::board::{self as tasks, GroupTask, Member};
use axum::Json;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use slovar_core::days::{day_bounds, local_date, midnight, plus, week_of, zone};
use slovar_core::groups::{Standing, places, standing};
use slovar_core::promise::{DayState, Days, Promise, TodayState, weekdays_of};
use slovar_kit::input::{Path, Query};
use slovar_kit::{At, Cx, Db, Result, record, together};
use std::collections::HashMap;
use uuid::Uuid;

record! {
    struct Person {
        group_id: Uuid,
        id: Uuid,
        user_id: Uuid,
        role: String,
        joined_at: At,
        name: Option<String>,
        time_zone: Option<String>,
        study_days_per_week: i16,
    }
}

impl Person {
    fn name(&self) -> &str {
        self.name.as_deref().unwrap_or("")
    }
}

/// [`Person`]'s columns, of `group_members m` and `users u`.
macro_rules! person {
    () => {
        "SELECT m.group_id, m.id, m.user_id, m.role, m.joined_at, u.name, u.time_zone, u.study_days_per_week
        FROM group_members m JOIN users u ON u.id = m.user_id "
    };
}

/// Me first, then by name.
fn as_friends(people: &mut [Person], me: Uuid) {
    people.sort_by_cached_key(|person| (person.id != me, person.name().to_lowercase()));
}

fn promised_by(people: &[Person]) -> Vec<(Uuid, i16)> {
    people.iter().map(|person| (person.user_id, person.study_days_per_week)).collect()
}

fn users(people: &[Person]) -> Vec<Uuid> {
    people.iter().map(|person| person.user_id).collect()
}

fn zone_of(group: &Mine) -> TimeZone {
    zone(&group.time_zone).unwrap_or(TimeZone::UTC)
}

// --- the list of my groups ---

#[derive(Serialize)]
pub struct Summary {
    #[serde(flatten)]
    group: GroupOut,
    /// Today by the promise: members promised today, and those of them who finished a lesson.
    today_promised: usize,
    today_done: usize,
    my_today: TodayState,
    members: Vec<Face>,
}

#[derive(Serialize)]
struct Face {
    name: String,
    is_me: bool,
    studied_today: bool,
}

/// My groups, each with its pulse before opening it.
pub async fn mine(cx: Cx) -> Result<Json<Vec<Summary>>> {
    const GROUPS: &str = concat!(
        "SELECT ",
        mine_columns!(),
        " FROM groups g JOIN group_members me ON me.group_id = g.id WHERE me.user_id = $1 ORDER BY me.joined_at"
    );
    const PEOPLE: &str = concat!(
        person!(),
        "WHERE m.group_id IN (SELECT mine.group_id FROM group_members mine WHERE mine.user_id = $1)"
    );
    let (groups, people) =
        together!(cx.db.all::<Mine>(GROUPS, &[&cx.user.id]), cx.db.all::<Person>(PEOPLE, &[&cx.user.id]))?;
    if groups.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let mut people_of: HashMap<Uuid, Vec<Person>> = HashMap::new();
    let promised = promised_by(&people);
    for person in people {
        people_of.entry(person.group_id).or_default().push(person);
    }
    // Each group has its own day, so each asks for its own; all in one trip.
    let today = |group: &Mine| {
        let (db, zone) = (&cx.db, zone_of(group));
        let ids = people_of.get(&group.id).map(|people| users(people)).unwrap_or_default();
        let day = local_date(cx.now, &zone);
        async move { Ok((day, promise::days(db, &ids, midnight(day, &zone), Some(&zone)).await?)) }
    };
    let (promises, studied) =
        together!(promise::load(&cx.db, &promised), futures_util::future::try_join_all(groups.iter().map(today)),)?;
    let summary = |(group, (day, studied)): (Mine, (Date, HashMap<Uuid, Days>))| {
        let mut people = people_of.remove(&group.id).unwrap_or_default();
        as_friends(&mut people, group.member_id);
        let state = |person: &Person| match (promises.get(&person.user_id), studied.get(&person.user_id)) {
            (Some(promise), Some(days)) => (promise.promised(day), promise.today_state(days, day)),
            _ => (false, TodayState::Off),
        };
        let states: Vec<(bool, TodayState)> = people.iter().map(state).collect();
        Summary {
            today_promised: states.iter().filter(|(promised, _)| *promised).count(),
            today_done: states.iter().filter(|(promised, state)| *promised && *state == TodayState::Done).count(),
            my_today: states.first().map_or(TodayState::Off, |(_, state)| *state),
            members: (people.iter().zip(&states))
                .map(|(person, (_, state))| Face {
                    name: person.name().into(),
                    is_me: person.id == group.member_id,
                    studied_today: *state == TodayState::Done,
                })
                .collect(),
            group: group.into(),
        }
    };
    Ok(Json(groups.into_iter().zip(studied).map(summary).collect()))
}

// --- one group ---

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Period {
    #[default]
    Week,
    Month,
    All,
}

impl Period {
    /// Its first and last day; all time has no first.
    fn bounds(self, today: Date) -> (Option<Date>, Date) {
        match self {
            Self::Week => (Some(week_of(today)[0]), week_of(today)[6]),
            Self::Month => (Some(today.first_of_month()), today.last_of_month()),
            Self::All => (None, today),
        }
    }
}

#[derive(Deserialize)]
pub struct Asked {
    #[serde(default)]
    period: Period,
}

#[derive(Serialize)]
pub struct Board {
    group: GroupOut,
    today: Date,
    today_promised: usize,
    today_done: usize,
    week_start: Date,
    week_end: Date,
    period: Period,
    period_start: Option<Date>,
    period_end: Date,
    rows: Vec<Row>,
    totals: Totals,
    assignments: Vec<Assignment>,
    has_tests: bool,
    latest_test: Option<LatestTest>,
    tasks: Vec<GroupTask>,
}

/// A member: their name and a member id only, never an e-mail or a user's id.
#[derive(Serialize)]
struct Row {
    member_id: Uuid,
    name: String,
    role: String,
    is_me: bool,
    /// Over the period: words first recalled in a later review, days a lesson was finished, cards
    /// answered.
    learned: i64,
    days: usize,
    cards: i64,
    /// For games to come; no screen shows it.
    rank: Option<usize>,
    promised_days: usize,
    week: [bool; 7],
    studied_today: bool,
    week_states: [DayState; 7],
    month_misses: usize,
    promise_today: TodayState,
    promise_weekdays: Vec<i16>,
    paused: bool,
    known: i64,
    /// Met, not yet known.
    learning: i64,
    decks: Vec<MemberDeck>,
}

#[derive(Serialize)]
struct MemberDeck {
    deck_id: String,
    title: String,
    word_count: i64,
    met: i64,
    learned: i64,
}

#[derive(Serialize)]
struct Totals {
    days: usize,
    learned: i64,
    cards: i64,
}

record! {
    struct Given {
        deck_id: String,
        title: String,
        owner_id: Option<Uuid>,
        due_on: Option<Date>,
        assigned_at: At,
        words: i64,
    }
}

/// A deck given to the group. It never changes a place on the board: everyone meets its words at
/// their own pace, or by its deadline.
#[derive(Serialize)]
struct Assignment {
    deck_id: String,
    title: String,
    due_on: Option<Date>,
    /// For that day's notification; no screen shows it (ADR 0054).
    my_standing: Option<Standing>,
    /// `None` once they left the group.
    author: Option<String>,
    is_mine: bool,
    word_count: i64,
    assigned_at: At,
    mine: i64,
    group: Together,
}

/// The whole group on one deck.
#[derive(Serialize)]
struct Together {
    met: i64,
    total: i64,
    finished: usize,
    learners: usize,
}

record! {
    #[derive(Clone, Copy, Default)]
    struct Words { met: i64, known: i64, learned: i64 }
}

/// Words met, known, and first recalled in the period, by member.
async fn words(
    db: &Db,
    users: &[Uuid],
    since: Option<Timestamp>,
    until: Timestamp,
    now: Timestamp,
) -> Result<HashMap<Uuid, Words>> {
    const SQL: &str = "SELECT user_id, count(*) AS met, count(*) FILTER (WHERE first_recalled_at < $4) AS known,
            count(*) FILTER (WHERE first_recalled_at < $3 AND ($2::timestamptz IS NULL OR first_recalled_at >= $2)) AS learned
        FROM user_word_progress WHERE user_id = ANY($1) GROUP BY user_id";
    let tomorrow = At(now + jiff::SignedDuration::from_hours(24));
    let rows = db.rows(SQL, &[&users, &since.map(At), &At(until), &tomorrow]).await?;
    rows.iter().map(|row| Ok((row.try_get("user_id")?, slovar_kit::db::Record::read(row)?))).collect()
}

/// For each deck given to the group and each member: its words met, and learned.
pub async fn deck_progress(db: &Db, group_id: Uuid) -> Result<HashMap<(String, Uuid), (i64, i64)>> {
    const SQL: &str = "SELECT x.deck_id, p.user_id, count(*), count(p.first_recalled_at)
        FROM deck_assignments a JOIN deck_words x ON x.deck_id = a.deck_id
        JOIN group_members m ON m.group_id = a.group_id
        JOIN user_word_progress p ON p.word_id = x.word_id AND p.user_id = m.user_id
        WHERE a.group_id = $1 AND a.removed_at IS NULL GROUP BY x.deck_id, p.user_id";
    let rows = db.rows(SQL, &[&group_id]).await?;
    rows.iter().map(|row| Ok(((row.try_get(0)?, row.try_get(1)?), (row.try_get(2)?, row.try_get(3)?)))).collect()
}

pub async fn show(cx: Cx, Path(group_id): Path<Uuid>, Query(asked): Query<Asked>) -> Result<Json<Board>> {
    const PEOPLE: &str = concat!(person!(), "WHERE m.group_id = $1");
    const GIVEN: &str = "SELECT a.deck_id, d.title, d.owner_id, a.due_on, a.assigned_at,
            (SELECT count(*) FROM deck_words WHERE deck_id = d.id) AS words
        FROM deck_assignments a JOIN decks d ON d.id = a.deck_id
        WHERE a.group_id = $1 AND a.removed_at IS NULL ORDER BY a.assigned_at";
    let db = &cx.db;
    let (group, mut people, given, group_tasks, latest) = together!(
        membership(db, &cx.user, group_id),
        db.all::<Person>(PEOPLE, &[&group_id]),
        db.all::<Given>(GIVEN, &[&group_id]),
        tasks::read(db, group_id),
        tests::latest(db, group_id, cx.now),
    )?;
    as_friends(&mut people, group.member_id);
    let zone = zone_of(&group);
    let today = local_date(cx.now, &zone);
    let week = week_of(today);
    let (first, last) = asked.period.bounds(today);
    // Only the days this page shows (ADR 0044): the week can start in last month, and the month's
    // misses need its start.
    let oldest = first.unwrap_or(jiff::civil::date(2000, 1, 1)).min(week[0]).min(today.first_of_month());
    let users = users(&people);
    let promised = promised_by(&people);
    let clock = |person: &Person| {
        let zone = person.time_zone.as_deref().and_then(slovar_core::days::zone);
        Member { user_id: person.user_id, member_id: person.id, zone: zone.unwrap_or(TimeZone::UTC) }
    };
    let members: Vec<Member> = people.iter().map(clock).collect();
    let (promises, studied, words, on_decks, tasks) = together!(
        promise::load(db, &promised),
        promise::days(db, &users, midnight(oldest, &zone), Some(&zone)),
        words(db, &users, first.map(|day| midnight(day, &zone)), day_bounds(last, &zone).1, cx.now),
        deck_progress(db, group_id),
        tasks::week(db, group_tasks, &members, week, today),
    )?;
    let on_deck = |deck: &Given, user: Uuid| on_decks.get(&(deck.deck_id.clone(), user)).copied().unwrap_or_default();

    let (nobody, nothing) = (Promise::default(), Days::new());
    let row = |person: &Person| {
        let promise = promises.get(&person.user_id).unwrap_or(&nobody);
        let mine = studied.get(&person.user_id).unwrap_or(&nothing);
        let words = words.get(&person.user_id).copied().unwrap_or_default();
        // The day after joining is the first that can be missed.
        let first_counted = Some(plus(local_date(person.joined_at.0, &zone), 1));
        let counted = || mine.iter().filter(|(day, _)| first.is_none_or(|first| **day >= first) && **day <= last);
        let state = promise.today_state(mine, today);
        Row {
            member_id: person.id,
            name: person.name().into(),
            role: person.role.clone(),
            is_me: person.id == group.member_id,
            learned: words.learned,
            days: counted().filter(|(_, day)| day.finished).count(),
            cards: counted().map(|(_, day)| day.answers).sum(),
            rank: None,
            promised_days: promise.promised_week(today).iter().filter(|promised| **promised).count(),
            week: week.map(|day| slovar_core::promise::done(mine, day)),
            studied_today: state == TodayState::Done,
            week_states: promise.week_states(mine, today, first_counted),
            month_misses: promise.month_misses(mine, today, first_counted),
            promise_today: state,
            promise_weekdays: weekdays_of(promise.mask_on(today)),
            paused: promise.pause.is_some_and(|(from, until)| (from..=until).contains(&today)),
            known: words.known,
            learning: (words.met - words.known).max(0),
            decks: (given.iter())
                .map(|deck| {
                    let (met, learned) = on_deck(deck, person.user_id);
                    let (deck_id, title) = (deck.deck_id.clone(), deck.title.clone());
                    MemberDeck { deck_id, title, word_count: deck.words, met, learned }
                })
                .collect(),
        }
    };
    let mut rows: Vec<Row> = people.iter().map(row).collect();
    let scores: Vec<_> = rows.iter().map(|row| (row.cards > 0).then_some((row.learned, row.days))).collect();
    for (row, place) in rows.iter_mut().zip(places(&scores)) {
        row.rank = place;
    }
    let promised_today: Vec<bool> =
        people.iter().map(|person| promises.get(&person.user_id).is_some_and(|p| p.promised(today))).collect();
    let assignment = |deck: &Given| {
        let met: Vec<i64> = users.iter().map(|user| on_deck(deck, *user).0).collect();
        let mine = on_deck(deck, cx.user.id).0;
        let given_on = local_date(deck.assigned_at.0, &zone);
        let author = people.iter().find(|person| Some(person.user_id) == deck.owner_id);
        Assignment {
            deck_id: deck.deck_id.clone(),
            title: deck.title.clone(),
            due_on: deck.due_on,
            my_standing: deck.due_on.map(|due_on| standing(mine, deck.words, given_on, due_on, today)),
            author: author.and_then(|person| person.name.clone()),
            is_mine: deck.owner_id == Some(cx.user.id),
            word_count: deck.words,
            assigned_at: deck.assigned_at,
            mine,
            group: Together {
                met: met.iter().map(|met| met.min(&deck.words)).sum(),
                total: deck.words * people.len() as i64,
                finished: met.iter().filter(|met| deck.words > 0 && **met >= deck.words).count(),
                learners: people.len(),
            },
        }
    };
    Ok(Json(Board {
        today,
        today_promised: promised_today.iter().filter(|promised| **promised).count(),
        today_done: rows.iter().zip(&promised_today).filter(|(row, promised)| **promised && row.studied_today).count(),
        week_start: week[0],
        week_end: week[6],
        period: asked.period,
        period_start: first,
        period_end: last,
        totals: Totals {
            days: rows.iter().map(|row| row.days).sum(),
            learned: rows.iter().map(|row| row.learned).sum(),
            cards: rows.iter().map(|row| row.cards).sum(),
        },
        assignments: given.iter().map(assignment).collect(),
        rows,
        has_tests: latest.is_some(),
        latest_test: latest.flatten(),
        tasks,
        group: group.into(),
    }))
}
