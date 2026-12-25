//! Spaced repetition: FSRS-6 (ADR 0012), and what Anki does around it (ADR 0025).
//!
//! The formulas and constants are the reference `fsrs` library's, with fuzzing off so schedules
//! can be tested. Around them: time since the last review is counted in the learner's days, a card
//! scheduled in days is due from the start of its day, and a better answer always waits at least a
//! day longer than the one below it.

use crate::days::{between, day_start, plus, study_day};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use std::f64::consts::E;

pub const AGAIN: i16 = 1;
pub const HARD: i16 = 2;
pub const GOOD: i16 = 3;
pub const EASY: i16 = 4;

pub const LEARNING: i16 = 1;
pub const REVIEW: i16 = 2;
pub const RELEARNING: i16 = 3;

/// «Помню хорошо»: in review, and likely recalled three weeks after the last one.
pub const WELL_LEARNED_DAYS: f64 = 21.0;

const RETENTION: f64 = 0.9;
const MAX_INTERVAL: f64 = 36_500.0;
const MIN_STABILITY: f64 = 0.001;
const LEARNING_STEPS: [SignedDuration; 2] = [SignedDuration::from_mins(1), SignedDuration::from_mins(10)];
const RELEARNING_STEPS: [SignedDuration; 1] = [SignedDuration::from_mins(10)];
const W: [f64; 21] = [
    0.212, 1.2931, 2.3065, 8.2956, 6.4133, 0.8334, 3.0194, 0.001, 1.8722, 0.1666, 0.796, 1.4835,
    0.0614, 0.2629, 1.6483, 0.6014, 1.8729, 0.5425, 0.0912, 0.0658, 0.1542,
];

/// A word's schedule, as `user_word_progress` keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub state: i16,
    pub step: Option<i16>,
    pub stability: Option<f64>,
    pub difficulty: Option<f64>,
    pub due_at: Timestamp,
    pub last_reviewed_at: Option<Timestamp>,
}

impl Card {
    /// In review or relearning: graduated at least once.
    pub fn is_review(&self) -> bool {
        matches!(self.state, REVIEW | RELEARNING)
    }
}

pub fn is_well_learned(state: i16, stability: Option<f64>) -> bool {
    state == REVIEW && stability.unwrap_or(0.0) >= WELL_LEARNED_DAYS
}

/// The schedule after rating a card at `now`; `card` is `None` for a word met for the first time.
pub fn review(card: Option<&Card>, rating: i16, now: Timestamp, zone: &TimeZone) -> Card {
    let (after, days) = step(card, rating, now, zone);
    let Some(mut days) = days else { return after };
    for lower in (HARD..rating).rev() {
        let (_, Some(below)) = step(card, lower, now, zone) else { break };
        days = days.max(below + i64::from(rating - lower));
    }
    Card { due_at: day_start(plus(study_day(now, zone), days), zone), ..after }
}

/// Seconds until the card comes back for each rating, shown under the buttons: minutes for a
/// learning step, whole days for a review.
pub fn previews(card: Option<&Card>, now: Timestamp, zone: &TimeZone) -> [i64; 4] {
    [AGAIN, HARD, GOOD, EASY].map(|rating| {
        let after = review(card, rating, now, zone);
        if after.state == REVIEW {
            between(study_day(now, zone), study_day(after.due_at, zone)) * 86_400
        } else {
            seconds(after.due_at.duration_since(now))
        }
    })
}

/// Rounded to a second, halves to even.
pub fn seconds(span: SignedDuration) -> i64 {
    span.as_secs_f64().round_ties_even() as i64
}

/// One FSRS review: the card after it, and its interval in days (`None` for a learning step).
fn step(card: Option<&Card>, rating: i16, now: Timestamp, zone: &TimeZone) -> (Card, Option<i64>) {
    let (state, at_step) = card.map_or((LEARNING, 0), |c| (c.state, c.step.unwrap_or(0)));
    let elapsed = card
        .and_then(|c| c.last_reviewed_at)
        .map(|last| between(study_day(last, zone), study_day(now, zone)).max(0));

    let (stability, difficulty) = match card.and_then(|c| Some((c.stability?, c.difficulty?))) {
        None => (W[rating as usize - 1].max(MIN_STABILITY), initial_difficulty(rating).clamp(1.0, 10.0)),
        Some((s, d)) => {
            let next = match elapsed {
                Some(0) => short_term(s, rating),
                // The library takes a card never reviewed as one with nothing left of it.
                None => long_term(s, d, 0.0, rating),
                Some(days) => long_term(s, d, retrievability(s, days), rating),
            };
            (next, next_difficulty(d, rating))
        }
    };

    let steps: &[SignedDuration] = match state {
        LEARNING => &LEARNING_STEPS,
        RELEARNING => &RELEARNING_STEPS,
        _ => &[],
    };
    let at = at_step.max(0) as usize;
    let wait = if state == REVIEW {
        (rating == AGAIN).then_some((RELEARNING, 0))
    } else if at >= steps.len() && rating != AGAIN {
        None
    } else {
        match rating {
            AGAIN => Some((state, 0)),
            HARD => Some((state, at)),
            GOOD if at + 1 < steps.len() => Some((state, at + 1)),
            _ => None,
        }
    };

    let (state, step, due_at, days) = match wait {
        Some((next, index)) => {
            let steps: &[SignedDuration] = if next == RELEARNING { &RELEARNING_STEPS } else { &LEARNING_STEPS };
            // «Трудно» on the first step waits between it and the second.
            let delay = match (rating, index, steps) {
                (HARD, 0, [only]) => *only * 3 / 2,
                (HARD, 0, [first, second, ..]) => (*first + *second) / 2,
                _ => steps[index],
            };
            (next, Some(index as i16), now + delay, None)
        }
        None => {
            let days = interval(stability);
            (REVIEW, None, now + SignedDuration::from_hours(24 * days), Some(days))
        }
    };
    let after = Card {
        state,
        step,
        stability: Some(stability),
        difficulty: Some(difficulty),
        due_at,
        last_reviewed_at: Some(now),
    };
    (after, days)
}

fn factor() -> f64 {
    0.9_f64.powf(1.0 / -W[20]) - 1.0
}

/// Days until recall falls to 90%, halves to even as the reference library rounds.
pub fn interval(stability: f64) -> i64 {
    let days = (stability / factor()) * (RETENTION.powf(1.0 / -W[20]) - 1.0);
    days.round_ties_even().clamp(1.0, MAX_INTERVAL) as i64
}

fn retrievability(stability: f64, days: i64) -> f64 {
    (1.0 + factor() * days as f64 / stability).powf(-W[20])
}

fn initial_difficulty(rating: i16) -> f64 {
    W[4] - E.powf(W[5] * f64::from(rating - 1)) + 1.0
}

fn next_difficulty(difficulty: f64, rating: i16) -> f64 {
    let delta = -(W[6] * f64::from(rating - 3));
    let damped = difficulty + (10.0 - difficulty) * delta / 9.0;
    (W[7] * initial_difficulty(EASY) + (1.0 - W[7]) * damped).clamp(1.0, 10.0)
}

fn short_term(stability: f64, rating: i16) -> f64 {
    let increase = E.powf(W[17] * (f64::from(rating - 3) + W[18])) * stability.powf(-W[19]);
    let increase = if rating == AGAIN { increase } else { increase.max(1.0) };
    (stability * increase).max(MIN_STABILITY)
}

fn long_term(s: f64, d: f64, recall: f64, rating: i16) -> f64 {
    let next = if rating == AGAIN {
        let long = W[11] * d.powf(-W[12]) * ((s + 1.0).powf(W[13]) - 1.0) * E.powf((1.0 - recall) * W[14]);
        long.min(s / E.powf(W[17] * W[18]))
    } else {
        let hard = if rating == HARD { W[15] } else { 1.0 };
        let easy = if rating == EASY { W[16] } else { 1.0 };
        let growth = E.powf(W[8]) * (11.0 - d) * s.powf(-W[9]) * (E.powf((1.0 - recall) * W[10]) - 1.0);
        s * (1.0 + growth * hard * easy)
    };
    next.max(MIN_STABILITY)
}
