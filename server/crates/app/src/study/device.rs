//! Lessons planned on the device (ADR 0062). It schedules each card and checks each spelling by
//! itself; its answers arrive later, each with the moment it was given, and are applied here by
//! the same functions the lesson's own routes use: the server's result is the one that counts.
//!
//! A device's lesson is made from its answers: the first creates it (origin `device`), each adds
//! its exercise to the plan, and `study.finish` closes it.
//!
//! Late answers count for the day they were given, within a guard: no later than a few minutes
//! ahead of the server, no older than 30 days, and never before this device's last contact, so
//! days the server has already seen can't be filled in afterwards.

use super::answer::{self, Known, Lesson, Response, known_columns};
use super::shelf::{Shelf, visible, words_left};
use super::words::{card_columns, word_columns};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use slovar_core::lesson::{Kind, Step};
use slovar_kit::db::Record;
use slovar_kit::input::{Int, Text};
use slovar_kit::{At, Cx, Result, record, together};
use std::collections::{HashMap, HashSet};
use tokio_postgres::types::Json as Jsonb;
use uuid::Uuid;

/// The device's correction of its clock is measured over the network: it can be off by a moment.
const AHEAD: SignedDuration = SignedDuration::from_mins(5);
/// Lessons are cleaned up after 35 days (ADR 0044), and a month is longer than anyone studies
/// without a connection.
const OLDEST: SignedDuration = SignedDuration::from_hours(30 * 24);
/// An answer given just before the last contact (in another tab, while the pack was on its way).
const CONTACT_SLACK: SignedDuration = SignedDuration::from_mins(5);

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SessionKind {
    Study,
    Hard,
    Spelling,
}

impl SessionKind {
    fn code(self) -> &'static str {
        match self {
            Self::Study => "study",
            Self::Hard => "hard",
            Self::Spelling => "spelling",
        }
    }
}

/// `c1`, `c2`… for cards, `s1`… for spelling: unique within the lesson.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
struct ExerciseId(String);

impl TryFrom<String> for ExerciseId {
    type Error = &'static str;
    fn try_from(id: String) -> Result<Self, &'static str> {
        let digits = id.strip_prefix(['c', 's']).unwrap_or("");
        let good = (1..=6).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        if good { Ok(Self(id)) } else { Err("c or s, then a number") }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub op_id: Uuid,
    device_id: Uuid,
    session_id: Uuid,
    session_kind: SessionKind,
    deck_id: Text<1, 64>,
    exercise_id: ExerciseId,
    word_id: Text<1, 64>,
    /// The word's first showing ever.
    #[serde(default)]
    new: bool,
    /// The slot whose letter was given.
    hint: Option<Int<0, 63>>,
    response: Response,
    /// On the server's clock.
    answered_at: At,
}

/// The end of a device's lesson: finished, or left for another one.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub op_id: Uuid,
    device_id: Uuid,
    session_id: Uuid,
    #[serde(default)]
    set_aside: bool,
    finished_at: At,
}

pub enum Taken {
    Applied,
    Duplicate,
    Refused(&'static str),
}
use Taken::{Applied, Duplicate, Refused};

record! {
    struct Session {
        id: Uuid,
        user_id: Uuid,
        origin: String,
        kind: String,
        deck_id: Option<String>,
        plan: Jsonb<Vec<Step>>,
        completed_at: Option<At>,
        set_aside_at: Option<At>,
    }
}

impl Session {
    fn is_closed(&self) -> bool {
        self.completed_at.is_some() || self.set_aside_at.is_some()
    }

    fn is_mine(&self, cx: &Cx) -> bool {
        self.user_id == cx.user.id && self.origin == "device"
    }
}

/// Everything a run of answers needs, read in one trip and kept up to date as they are applied:
/// each answer then costs one trip of its own.
pub struct Desk {
    contacts: HashMap<Uuid, At>,
    sessions: HashMap<Uuid, Session>,
    /// Each lesson's answered exercises: id, word, whether a card.
    answered: HashMap<Uuid, HashMap<String, (String, bool)>>,
    words: HashMap<String, Known>,
    /// Which of the words are in which deck.
    in_deck: HashSet<(String, String)>,
}

impl Desk {
    pub async fn read(cx: &Cx, answers: &[&Answer], ends: &[&Finish]) -> Result<Self> {
        const WORDS: &str = concat!(
            "SELECT ",
            known_columns!(),
            " FROM words w LEFT JOIN user_word_progress p ON p.word_id = w.id AND p.user_id = $1
            LEFT JOIN spelling_progress l ON l.word_id = w.id AND l.user_id = $1 WHERE w.id = ANY($2)"
        );
        let sessions: Vec<Uuid> =
            answers.iter().map(|a| a.session_id).chain(ends.iter().map(|end| end.session_id)).collect();
        let words: Vec<&str> = answers.iter().map(|answer| &*answer.word_id).collect();
        let decks: Vec<&str> = answers.iter().map(|answer| &*answer.deck_id).collect();
        let db = &cx.db;
        let (contacts, sessions, answered, words, in_deck) = together!(
            db.rows("SELECT device_id, last_contact_at FROM sync_devices WHERE user_id = $1", &[&cx.user.id]),
            db.all::<Session>(
                "SELECT id, user_id, origin, kind, deck_id, plan, completed_at, set_aside_at
                FROM learning_sessions WHERE id = ANY($1)",
                &[&sessions]
            ),
            db.rows(
                "SELECT session_id, exercise_id, word_id, exercise_type = 'card' FROM review_attempts
                WHERE session_id = ANY($1) AND user_id = $2",
                &[&sessions, &cx.user.id]
            ),
            db.rows(WORDS, &[&cx.user.id, &words]),
            db.rows(
                "SELECT deck_id, word_id FROM deck_words WHERE deck_id = ANY($1) AND word_id = ANY($2)",
                &[&decks, &words]
            ),
        )?;
        let mut desk = Self {
            contacts: contacts.iter().map(|row| Ok((row.try_get(0)?, row.try_get(1)?))).collect::<Result<_>>()?,
            sessions: sessions.into_iter().map(|session| (session.id, session)).collect(),
            answered: HashMap::new(),
            words: HashMap::new(),
            in_deck: in_deck.iter().map(|row| Ok((row.try_get(0)?, row.try_get(1)?))).collect::<Result<_>>()?,
        };
        for row in &answered {
            let exercise = (row.try_get(1)?, (row.try_get(2)?, row.try_get(3)?));
            desk.answered.entry(row.try_get(0)?).or_default().extend([exercise]);
        }
        for row in &words {
            let known = Known::read(row)?;
            desk.words.insert(known.word.id.clone(), known);
        }
        Ok(desk)
    }

    /// Why something dated `moment` can't be taken from this device.
    fn refusal(&self, device: Uuid, moment: Timestamp, now: Timestamp) -> Option<&'static str> {
        if moment > now + AHEAD {
            return Some("in_future");
        }
        if moment < now - OLDEST {
            return Some("too_old");
        }
        match self.contacts.get(&device) {
            // A device studies from a pack, and fetching one is its first contact.
            None => Some("unknown_device"),
            Some(contact) if moment < contact.0 - CONTACT_SLACK => Some("before_last_contact"),
            Some(_) => None,
        }
    }

    /// One answer, applied at the moment it was given. Everything is checked before anything is
    /// written. A deck I may not study is an error, which sync reports as a refusal.
    pub async fn answer(&mut self, cx: &Cx, op: &Answer) -> Result<Taken> {
        let moment = op.answered_at.0;
        if let Some(code) = self.refusal(op.device_id, moment, cx.now) {
            return Ok(Refused(code));
        }
        let spelling = matches!(op.response, Response::Spelling(_));
        if spelling != (op.session_kind == SessionKind::Spelling) || spelling != op.exercise_id.0.starts_with('s') {
            return Ok(Refused("wrong_response"));
        }
        match self.sessions.get(&op.session_id) {
            // Never say whose it is.
            Some(session) if !session.is_mine(cx) => return Ok(Refused("id_taken")),
            Some(session)
                if session.kind != op.session_kind.code() || session.deck_id.as_deref() != Some(&*op.deck_id) =>
            {
                return Ok(Refused("session_mismatch"));
            }
            Some(session) if session.is_closed() => return Ok(Refused("session_closed")),
            // Later answers stand even if the deck is no longer mine to study: they were given
            // while it was, as an open lesson's are online.
            Some(_) => {}
            None => {
                visible(&cx.db, &cx.settings, &cx.user, &op.deck_id).await?;
            }
        }
        let answered = self.answered.get(&op.session_id);
        if answered.is_some_and(|answered| answered.contains_key(&op.exercise_id.0)) {
            return Ok(Duplicate);
        }
        // Spelling may be of any word of the deck; hard words are of words already met.
        let word_id = op.word_id.to_string();
        let known = self.words.get_mut(&word_id);
        let known = known.filter(|_| self.in_deck.contains(&(op.deck_id.to_string(), word_id.clone())));
        let Some(known) = known else { return Ok(Refused("word_not_found")) };
        if op.session_kind == SessionKind::Hard && known.card.is_none() {
            return Ok(Refused("not_met"));
        }
        let repeat = answered.is_some_and(|all| all.values().any(|(word, card)| *card && *word == word_id));

        let mut plan = match self.sessions.get(&op.session_id) {
            Some(session) => session.plan.0.clone(),
            None => {
                begin(cx, op).await?;
                Vec::new()
            }
        };
        plan.push(Step {
            id: op.exercise_id.0.clone(),
            kind: if spelling { Kind::Spelling } else { Kind::Card },
            word_id: word_id.clone(),
            new: op.new,
            tiles: None,
            hint: op.hint.map(|slot| slot.0 as usize),
        });
        let index = plan.len() - 1;
        let practice = op.session_kind == SessionKind::Hard;
        let lesson = Lesson { id: op.session_id, practice, plan: &mut plan, plan_changed: true };
        match &op.response {
            Response::Spelling(spelled) => {
                answer::spell(&cx.db, &cx.user, lesson, index, known, spelled, moment).await?;
            }
            Response::Rating(rating) => {
                let rating = rating.rating.0 as i16;
                answer::rate(&cx.db, &cx.user, lesson, index, known, rating, repeat, false, moment).await?;
            }
        }
        // Kept now that it is written: a refused one leaves nothing behind.
        let session = self.sessions.entry(op.session_id).or_insert_with(|| Session {
            id: op.session_id,
            user_id: cx.user.id,
            origin: "device".into(),
            kind: op.session_kind.code().into(),
            deck_id: Some(op.deck_id.to_string()),
            plan: Jsonb(Vec::new()),
            completed_at: None,
            set_aside_at: None,
        });
        session.plan = Jsonb(plan);
        self.answered.entry(op.session_id).or_default().insert(op.exercise_id.0.clone(), (word_id, !spelling));
        Ok(Applied)
    }

    /// The end of a device's lesson. Its days count once it is finished, as any lesson's do.
    pub async fn finish(&mut self, cx: &Cx, op: &Finish) -> Result<Taken> {
        match self.sessions.get(&op.session_id).filter(|session| session.is_mine(cx)) {
            // A lesson nothing was answered in is never sent.
            None => return Ok(Refused("session_not_found")),
            Some(session) if session.is_closed() => return Ok(Duplicate),
            Some(_) => {}
        }
        if let Some(code) = self.refusal(op.device_id, op.finished_at.0, cx.now) {
            return Ok(Refused(code));
        }
        // Never before its own answers, whatever the device's clock said.
        const SQL: &str = "UPDATE learning_sessions s SET completed_at = CASE WHEN $3 THEN NULL ELSE e.at END,
                set_aside_at = CASE WHEN $3 THEN e.at END
            FROM (SELECT greatest($2, max(answered_at)) AS at FROM review_attempts WHERE session_id = $1) e
            WHERE s.id = $1";
        cx.db.run(SQL, &[&op.session_id, &op.finished_at, &op.set_aside]).await?;
        if let Some(session) = self.sessions.get_mut(&op.session_id) {
            session.completed_at = Some(op.finished_at);
        }
        Ok(Applied)
    }
}

/// The lesson a first answer creates.
async fn begin(cx: &Cx, op: &Answer) -> Result<()> {
    let mut plan = (None, None);
    if op.session_kind == SessionKind::Study {
        // The day's plan as it stood when the lesson began.
        let zone = cx.user.zone();
        let (shelf, left) = together!(
            Shelf::load(&cx.db, &cx.settings, &cx.user, op.answered_at.0, &zone),
            words_left(&cx.db, &cx.settings, &cx.user),
        )?;
        let today = shelf.plan(shelf.deck(&op.deck_id)?);
        plan = (Some(today.recorded_target(left) as i16), Some(cx.user.study_days_per_week));
    }
    const SQL: &str = "INSERT INTO learning_sessions
            (id, user_id, deck_id, kind, plan, started_at, origin, day_target, promised_days)
        VALUES ($1, $2, $3, $4, '[]', $5, 'device', $6, $7)";
    let (deck, kind) = (&*op.deck_id, op.session_kind.code());
    cx.db.run(SQL, &[&op.session_id, &cx.user.id, &deck, &kind, &op.answered_at, &plan.0, &plan.1]).await?;
    Ok(())
}
