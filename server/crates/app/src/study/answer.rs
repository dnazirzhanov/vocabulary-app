//! One answer: what it does to the word's schedule and to its place on the spelling ladder. The
//! same code takes an answer given now and one a device sends later (ADR 0062).
//!
//! An answer is one statement, so it is one trip and all or nothing; the unique
//! `(session_id, exercise_id)` refuses a second one before anything else changes.

use super::words::{Word, card_of};
use jiff::Timestamp;
use serde::Deserialize;
use slovar_core::fsrs::{self, Card};
use slovar_core::ladder::{self, Spelled};
use slovar_core::lesson::{REQUEUE_WITHIN_SECONDS, Step, requeue};
use slovar_core::spelling;
use slovar_kit::auth::User;
use slovar_kit::db::{Record, Row};
use slovar_kit::input::{Int, Text};
use slovar_kit::{At, Db, Result};
use tokio_postgres::types::Json;
use uuid::Uuid;

/// A new word's first showing, and a review: they mark introductions, never shown as points.
const INTRODUCED_POINTS: i16 = 10;
const REVIEWED_POINTS: i16 = 5;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Response {
    Rating(Rating),
    Spelling(Spelling),
}

/// 1 Снова, 2 Трудно, 3 Хорошо, 4 Легко.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rating {
    pub rating: Int<1, 4>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spelling {
    /// The letters chosen, in order: checked and discarded, never kept.
    pub answer: Text<0, 64>,
    /// Listened to first (ADR 0047).
    #[serde(default)]
    pub heard: bool,
}

/// The word an answer is about, and where the learner stands on it; an answer moves it on.
pub struct Known {
    pub word: Word,
    pub card: Option<Card>,
    /// Recalled in a review before.
    recalled: bool,
    spelled: Option<Spelled>,
}

/// The columns [`Known`] reads, of `words w`, `user_word_progress p` and `spelling_progress l`.
macro_rules! known_columns {
    () => {
        concat!(
            word_columns!(),
            ", ",
            card_columns!(),
            ", p.first_recalled_at IS NOT NULL AS recalled, l.rung, l.due_at AS spelling_due_at, l.last_spelled_at"
        )
    };
}
pub(crate) use known_columns;

impl Record for Known {
    fn read(row: &Row) -> Result<Self> {
        let spelled = match row.try_get::<_, Option<i16>>("rung")? {
            Some(rung) => {
                let (due_at, last_spelled_at) = (row.try_get("spelling_due_at")?, row.try_get("last_spelled_at")?);
                Some(Spelled { rung, due_at, last_spelled_at })
            }
            None => None,
        };
        Ok(Self { word: Word::read(row)?, card: card_of(row)?, recalled: row.try_get("recalled")?, spelled })
    }
}

/// The lesson an answer belongs to.
pub struct Lesson<'a> {
    pub id: Uuid,
    /// Hard words: practice, which leaves the schedule as it is.
    pub practice: bool,
    pub plan: &'a mut Vec<Step>,
    /// Whether this answer has already changed the plan (a device's lesson grows as it comes).
    pub plan_changed: bool,
}

pub struct Rated {
    pub due_at: Timestamp,
    /// Where a forgotten card comes back in this lesson.
    pub again: Option<usize>,
    /// The word's schedule now.
    pub card: Card,
}

/// Rates the card at `index`. `repeat`: the word was already shown in this lesson. `comes_back`:
/// off for a device's lesson, which has shown a forgotten card again by itself.
#[expect(clippy::too_many_arguments, reason = "the facts of one answer")]
pub async fn rate(
    db: &Db,
    user: &User,
    lesson: Lesson<'_>,
    index: usize,
    known: &mut Known,
    rating: i16,
    repeat: bool,
    comes_back: bool,
    now: Timestamp,
) -> Result<Rated> {
    let before = known.card;
    let before = before.as_ref();
    let step = lesson.plan[index].clone();
    // One given offline earlier than an answer already here is scheduled from that answer's time;
    // it still counts for the moment it was given.
    let scheduled_at = before.and_then(|card| card.last_reviewed_at).map_or(now, |last| last.max(now));
    // Only a card's first showing in a lesson is a review; the others are part of relearning it.
    let was_review = before.is_some_and(Card::is_review) && !repeat;
    let after = match before {
        Some(card) if lesson.practice => *card,
        _ => fsrs::review(before, rating, scheduled_at, &user.zone()),
    };
    let points = match () {
        () if lesson.practice => 0,
        () if step.new && before.is_none() => INTRODUCED_POINTS,
        () if was_review => REVIEWED_POINTS,
        () => 0,
    };
    // Due again within minutes: shown again in this lesson. A review due at 4 AM is not, even
    // when answered at 3:55. In practice only a forgotten card comes round again.
    let soon = after.state != fsrs::REVIEW && fsrs::seconds(after.due_at.duration_since(now)) <= REQUEUE_WITHIN_SECONDS;
    let wanted = comes_back && if lesson.practice { rating == fsrs::AGAIN } else { soon };
    let again = if wanted { requeue(lesson.plan, index, &step.word_id) } else { None };
    let plan = (again.is_some() || lesson.plan_changed).then_some(Json(&*lesson.plan));

    let missed = i32::from(rating == fsrs::AGAIN);
    let lapsed = i32::from(rating == fsrs::AGAIN && before.is_some_and(|card| card.state != fsrs::LEARNING));
    let recalled = (was_review && rating != fsrs::AGAIN && !known.recalled).then_some(At(now));
    db.run(
        RATE,
        &[
            &lesson.id,
            &user.id,
            &step.word_id,
            &step.id,
            &rating,
            &was_review,
            &At(now),
            &At(after.due_at),
            &points,
            &!lesson.practice,
            &after.state,
            &after.step,
            &after.stability,
            &after.difficulty,
            &after.last_reviewed_at.map(At),
            &At(scheduled_at),
            &(1 - missed),
            &missed,
            &lapsed,
            &recalled,
            &plan,
        ],
    )
    .await?;
    known.recalled |= recalled.is_some();
    if !lesson.practice {
        known.card = Some(after);
    }
    Ok(Rated { due_at: after.due_at, again, card: after })
}

const RATE: &str = "
    WITH answer AS (
        INSERT INTO review_attempts
            (session_id, user_id, word_id, exercise_id, exercise_type, rating, was_review, answered_at, due_after, points)
        VALUES ($1, $2, $3, $4, 'card', $5, $6, $7, $8, $9) RETURNING id
    ), schedule AS (
        INSERT INTO user_word_progress AS p
            (user_id, word_id, introduced_at, last_seen_at, fsrs_state, fsrs_step, stability, difficulty, due_at,
             last_reviewed_at, correct_count, incorrect_count)
        SELECT $2::uuid, $3::text, $16::timestamptz, $16::timestamptz, $11::int2, $12::int2, $13::float8, $14::float8,
            $8::timestamptz, $15::timestamptz, $17::int4, $18::int4
        WHERE $10::bool
        ON CONFLICT (user_id, word_id) DO UPDATE SET
            fsrs_state = excluded.fsrs_state, fsrs_step = excluded.fsrs_step, stability = excluded.stability,
            difficulty = excluded.difficulty, due_at = excluded.due_at, last_reviewed_at = excluded.last_reviewed_at,
            last_seen_at = excluded.last_seen_at, review_count = p.review_count + 1, lapses = p.lapses + $19::int4,
            correct_count = p.correct_count + excluded.correct_count,
            incorrect_count = p.incorrect_count + excluded.incorrect_count,
            first_recalled_at = coalesce(p.first_recalled_at, $20::timestamptz)
    ), recalled_in_practice AS (
        UPDATE user_word_progress SET first_recalled_at = $20::timestamptz
        WHERE NOT $10::bool AND $20::timestamptz IS NOT NULL AND user_id = $2 AND word_id = $3
    )
    UPDATE learning_sessions SET plan = $21::jsonb WHERE id = $1 AND $21::jsonb IS NOT NULL";

/// Checks a built word; only the first try is kept. Returns whether it was right.
pub async fn spell(
    db: &Db,
    user: &User,
    lesson: Lesson<'_>,
    index: usize,
    known: &mut Known,
    response: &Spelling,
    now: Timestamp,
) -> Result<bool> {
    let step = &lesson.plan[index];
    let correct = spelling::is_correct(&response.answer, &known.word.headword);
    // Hinted or heard is not spelled from memory: a miss on the ladder (ADR 0026, 0047).
    let right = correct && step.hint.is_none() && !response.heard;
    // A word no lesson has shown is practice, off the ladder (ADR 0064), unless a group's test
    // has put it there.
    let on_ladder = known.card.is_some() || known.spelled.is_some();
    // A try sent late, earlier than one already here, moves the word as of that later one.
    let moment = known.spelled.map_or(now, |spelled| spelled.last_spelled_at.max(now));
    let after = ladder::after(known.spelled.as_ref(), right, moment, &user.zone());
    let plan = lesson.plan_changed.then_some(Json(&*lesson.plan));
    db.run(
        SPELL,
        &[
            &lesson.id,
            &user.id,
            &step.word_id,
            &step.id,
            &correct,
            &At(now),
            &on_ladder,
            &after.rung,
            &At(after.due_at),
            &At(after.last_spelled_at),
            &i32::from(!right),
            &plan,
        ],
    )
    .await?;
    if on_ladder {
        known.spelled = Some(after);
    }
    Ok(correct)
}

const SPELL: &str = "
    WITH answer AS (
        INSERT INTO review_attempts (session_id, user_id, word_id, exercise_id, exercise_type, correct, answered_at, points)
        VALUES ($1, $2, $3, $4, 'spelling', $5, $6, 0) RETURNING id
    ), place AS (
        INSERT INTO spelling_progress AS l (user_id, word_id, rung, due_at, last_spelled_at, misses)
        SELECT $2::uuid, $3::text, $8::int2, $9::timestamptz, $10::timestamptz, $11::int4 WHERE $7::bool
        ON CONFLICT (user_id, word_id) DO UPDATE SET rung = excluded.rung, due_at = excluded.due_at,
            last_spelled_at = excluded.last_spelled_at, misses = l.misses + excluded.misses
    )
    UPDATE learning_sessions SET plan = $12::jsonb WHERE id = $1 AND $12::jsonb IS NOT NULL";
