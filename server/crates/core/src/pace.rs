//! How many new words today, and when to suggest another pace (ADR 0010, 0028).

use crate::days::{between, plus};
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const DEFAULT_TARGET: i64 = 5;
pub const MAX_TARGET: i64 = 100;
/// Extra new words one deck can hold for a day.
pub const MAX_EXTRA: i64 = 200;
pub const HISTORY_DAYS: i64 = 14;
pub const DISMISS_QUIET_DAYS: i64 = 7;
const MAX_LESSON_WORDS: i64 = 10;
const BONUS_LESSON_WORDS: i64 = 5;
const RAMP_MIN_TARGET: i64 = 10;
/// Share of the target in the first and second week.
const RAMP_SHARES: [f64; 2] = [0.5, 0.75];
const REVIEWS_PER_WORD: i64 = 5;
const DEBT_FLOOR: i64 = 20;
const DEFAULT_SECONDS: f64 = 10.0;
/// Longer pauses are breaks, not answering time.
const MAX_GAP: f64 = 120.0;
const MIN_GAPS: usize = 20;

/// 0 or 1 while a large target is warming up; `None` once all of it applies.
pub fn ramp_week(target: i64, enabled: bool, started: Option<Date>, today: Date) -> Option<i64> {
    let started = started.filter(|_| enabled && target >= RAMP_MIN_TARGET)?;
    let week = between(started, today).div_euclid(7);
    (0..RAMP_SHARES.len() as i64).contains(&week).then_some(week)
}

fn ramped(target: i64, week: Option<i64>) -> i64 {
    week.map_or(target, |week| ((target as f64 * RAMP_SHARES[week as usize]).ceil() as i64).max(1))
}

/// An even share of what was left this morning over the days before the deadline's own day, which
/// is for review.
pub fn deadline_share(left: i64, today: Date, due_on: Date) -> i64 {
    match between(today, due_on) {
        _ if left <= 0 => 0,
        ..=1 => left,
        days => (left + days - 1) / days,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DayPlan {
    pub target: i64,
    /// The pace (warming up), or the deadline's share when larger, plus today's extra words.
    pub goal: i64,
    pub ramp_week: Option<i64>,
    pub new_today: i64,
    pub remaining: i64,
    pub next_lesson_size: i64,
    pub bonus: bool,
    pub blocked_by_reviews: bool,
    pub due: i64,
    pub debt_limit: i64,
    pub deadline: Option<Date>,
    pub deadline_share: i64,
    pub extra: i64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Day {
    pub target: i64,
    pub ramp_week: Option<i64>,
    pub new_today: i64,
    pub due: i64,
    pub deadline: Option<Date>,
    pub share: i64,
    pub extra: i64,
}

pub fn plan_day(day: Day) -> DayPlan {
    let goal = ramped(day.target, day.ramp_week).max(day.share) + day.extra;
    let remaining = (goal - day.new_today).max(0);
    let debt_limit = DEBT_FLOOR.max(2 * REVIEWS_PER_WORD * day.target);
    DayPlan {
        target: day.target,
        goal,
        ramp_week: day.ramp_week,
        new_today: day.new_today,
        remaining,
        next_lesson_size: if remaining > 0 { remaining.min(MAX_LESSON_WORDS) } else { BONUS_LESSON_WORDS },
        bonus: remaining == 0,
        // A deadline wins over the backlog: its words must be met in time.
        blocked_by_reviews: day.due >= debt_limit && day.deadline.is_none(),
        due: day.due,
        debt_limit,
        deadline: day.deadline,
        deadline_share: day.share,
        extra: day.extra,
    }
}

impl DayPlan {
    /// New words the plan still allows today.
    pub fn allowance(&self) -> i64 {
        if self.blocked_by_reviews { 0 } else { self.remaining }
    }

    /// The day's plan as a lesson records it (ADR 0015); 0 when no new word is possible today.
    pub fn recorded_target(&self, left: i64) -> i64 {
        if self.blocked_by_reviews { 0 } else { self.goal.min(self.new_today + left) }
    }
}

/// The median answering time, once there is enough of it to trust.
pub fn seconds_per_exercise(gaps: &[f64]) -> f64 {
    let mut usable: Vec<f64> = gaps.iter().copied().filter(|gap| *gap > 0.0 && *gap <= MAX_GAP).collect();
    if usable.len() < MIN_GAPS {
        return DEFAULT_SECONDS;
    }
    usable.sort_by(f64::total_cmp);
    let middle = usable.len() / 2;
    let median = if usable.len() % 2 == 1 { usable[middle] } else { (usable[middle - 1] + usable[middle]) / 2.0 };
    tenths(median)
}

/// One decimal, halves to even.
pub fn tenths(value: f64) -> f64 {
    (value * 10.0).round_ties_even() / 10.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    Lower,
    Raise,
}

impl Change {
    pub fn name(self) -> &'static str {
        match self {
            Self::Lower => "lower",
            Self::Raise => "raise",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Suggestion {
    pub change: Change,
    pub value: i64,
    pub reason: &'static str,
    pub achieved_per_day: Option<f64>,
    pub recall: Option<f64>,
}

/// Reviews over the last month, and how many of them were recalled.
#[derive(Clone, Copy, Debug, Default)]
pub struct Recall {
    pub recalled: i64,
    pub reviewed: i64,
}

/// Another target the learner might prefer. `history` is new words by day.
pub fn suggest(
    target: i64,
    history: &[(Date, i64)],
    today: Date,
    recall: Recall,
    blocked: bool,
    ramping: bool,
    quiet: &HashSet<Change>,
) -> Option<Suggestion> {
    if ramping {
        return None;
    }
    let rate = (recall.reviewed > 0).then_some(recall.recalled as f64 / recall.reviewed as f64);
    let mut past: Vec<_> = history.iter().copied().filter(|(day, _)| *day < today).collect();
    past.sort();

    if !quiet.contains(&Change::Lower) && target > 1 {
        // Days without new words say nothing about the target. The last five that had some.
        let learned: Vec<i64> = past.iter().rev().map(|(_, new)| *new).filter(|new| *new > 0).take(5).collect();
        if learned.iter().filter(|new| **new < target).count() >= 3 {
            let achieved = learned.iter().sum::<i64>() as f64 / learned.len() as f64;
            let value = (achieved.ceil() as i64).max(1);
            if value < target {
                let achieved_per_day = Some(achieved);
                return Some(Suggestion {
                    change: Change::Lower,
                    value,
                    reason: "missed_target",
                    achieved_per_day,
                    recall: None,
                });
            }
        }
        if let Some(rate) = rate
            && recall.reviewed >= 20
            && rate < 0.6
        {
            let value = ((target as f64 * 0.7).floor() as i64).max(1);
            if value < target {
                return Some(Suggestion {
                    change: Change::Lower,
                    value,
                    reason: "low_recall",
                    achieved_per_day: None,
                    recall: Some(rate),
                });
            }
        }
    }
    if !quiet.contains(&Change::Raise) && target < MAX_TARGET && !blocked {
        let since = plus(today, -7);
        let hits = past.iter().filter(|(day, new)| *day >= since && *new >= target).count();
        if let Some(rate) = rate
            && hits >= 5
            && recall.reviewed >= 10
            && rate >= 0.85
        {
            let value = ((target as f64 * 1.3).round_ties_even() as i64).max(target + 1).min(MAX_TARGET);
            return Some(Suggestion {
                change: Change::Raise,
                value,
                reason: "steady",
                achieved_per_day: None,
                recall: Some(rate),
            });
        }
    }
    None
}
