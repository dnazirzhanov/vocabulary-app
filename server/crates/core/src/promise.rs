//! The promise (ADR 0039): the weekdays a learner promised to study, and the records built on it.
//! A promised day is done when a lesson was finished that day, missed when it is over and none
//! was. Days off and paused days are neither. Nothing here ranks anyone.
//!
//! Weekdays are 0 (Monday) to 6 (Sunday); a set of them is a bitmask, Monday = 1.

use crate::days::{between, plus, week_of};
use jiff::civil::Date;
use serde::Serialize;
use std::collections::BTreeMap;

/// The row every history starts with: before any day ever looked at.
pub const BASELINE: Date = jiff::civil::date(2020, 1, 1);
pub const MAX_PAUSE_DAYS: i64 = 31;

/// The old «N days a week» spread over the week, so «3» is Пн Ср Пт, not Пн Вт Ср.
const PRESETS: [i16; 7] = [0b000_0001, 0b000_1001, 0b001_0101, 0b001_1011, 0b001_1111, 0b011_1111, 0b111_1111];

pub fn mask_of(weekdays: &[i64]) -> i16 {
    weekdays.iter().fold(0, |mask, weekday| mask | 1 << weekday)
}

pub fn weekdays_of(mask: i16) -> Vec<i16> {
    (0..7).filter(|weekday| mask >> weekday & 1 == 1).collect()
}

pub fn preset(days_a_week: i16) -> i16 {
    PRESETS[days_a_week.clamp(1, 7) as usize - 1]
}

fn weekday(day: Date) -> i8 {
    day.weekday().to_monday_zero_offset()
}

/// One day as the records need it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Studied {
    /// Every card answered that day.
    pub answers: i64,
    /// A lesson of any kind finished that day: the day counts.
    pub finished: bool,
}

pub type Days = BTreeMap<Date, Studied>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub from: Date,
    pub weekdays: i16,
    /// The study time promised with it (ADR 0071): start minute and minutes.
    pub time: Option<(i16, i16)>,
}

/// One learner's promise through time.
#[derive(Clone, Debug, Default)]
pub struct Promise {
    /// In force before any recorded change.
    pub default_days: i16,
    /// Oldest first.
    pub changes: Vec<Change>,
    pub pause: Option<(Date, Date)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DayState {
    Done,
    Missed,
    Today,
    Later,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TodayState {
    Done,
    Pending,
    Off,
}

pub fn done(days: &Days, day: Date) -> bool {
    days.get(&day).is_some_and(|studied| studied.finished)
}

impl Promise {
    fn in_force(&self, day: Date) -> Option<&Change> {
        self.changes.iter().take_while(|change| change.from <= day).last()
    }

    pub fn mask_on(&self, day: Date) -> i16 {
        self.in_force(day).map_or_else(|| preset(self.default_days), |change| change.weekdays)
    }

    pub fn time_on(&self, day: Date) -> Option<(i16, i16)> {
        self.in_force(day)?.time
    }

    pub fn promised(&self, day: Date) -> bool {
        let paused = self.pause.is_some_and(|(from, until)| (from..=until).contains(&day));
        !paused && self.mask_on(day) >> weekday(day) & 1 == 1
    }

    /// `first_counted`: the first day that can be missed (the day after joining a group).
    pub fn day_state(&self, days: &Days, day: Date, today: Date, first_counted: Option<Date>) -> DayState {
        let promised = self.promised(day);
        match () {
            () if day > today => {
                if promised {
                    DayState::Later
                } else {
                    DayState::Off
                }
            }
            () if done(days, day) => DayState::Done,
            () if day == today => {
                if promised {
                    DayState::Today
                } else {
                    DayState::Off
                }
            }
            () if promised && first_counted.is_none_or(|first| day >= first) => DayState::Missed,
            () => DayState::Off,
        }
    }

    pub fn week_states(&self, days: &Days, today: Date, first_counted: Option<Date>) -> [DayState; 7] {
        week_of(today).map(|day| self.day_state(days, day, today, first_counted))
    }

    /// Promised days missed this calendar month, up to yesterday.
    pub fn month_misses(&self, days: &Days, today: Date, first_counted: Option<Date>) -> usize {
        let first = today.first_of_month();
        let start = first_counted.map_or(first, |counted| counted.max(first));
        (0..between(start, today))
            .map(|n| plus(start, n))
            .filter(|day| self.promised(*day) && !done(days, *day))
            .count()
    }

    pub fn today_state(&self, days: &Days, today: Date) -> TodayState {
        match () {
            () if done(days, today) => TodayState::Done,
            () if self.promised(today) => TodayState::Pending,
            () => TodayState::Off,
        }
    }

    pub fn promised_week(&self, today: Date) -> [bool; 7] {
        week_of(today).map(|day| self.promised(day))
    }

    /// Every promised day of the week done; `None` when nothing was promised (a paused week).
    pub fn week_kept(&self, days: &Days, week: [Date; 7]) -> Option<bool> {
        let mut promised = week.into_iter().filter(|day| self.promised(*day)).peekable();
        promised.peek()?;
        Some(promised.all(|day| done(days, day)))
    }

    /// Weeks in a row with every promised day done. This week counts once it is complete, so one
    /// under way never shows the streak as broken; a paused week neither counts nor breaks it.
    pub fn week_streak(&self, days: &Days, today: Date) -> usize {
        let kept = |weeks_ago: i64| self.week_kept(days, week_of(plus(today, -7 * weeks_ago)));
        let this_week = usize::from(kept(0) == Some(true));
        let before = (1..=53).map(kept).take_while(|kept| *kept != Some(false));
        this_week + before.filter(|kept| *kept == Some(true)).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const MONDAY: Date = date(2026, 9, 7);

    fn promise(mask: i16) -> Promise {
        Promise { default_days: 7, changes: vec![Change { from: BASELINE, weekdays: mask, time: None }], pause: None }
    }

    fn studied(days: &[Date]) -> Days {
        days.iter().map(|day| (*day, Studied { answers: 1, finished: true })).collect()
    }

    #[test]
    fn presets_spread_the_days() {
        assert_eq!(weekdays_of(preset(2)), [0, 3]);
        assert_eq!(weekdays_of(preset(3)), [0, 2, 4]);
        assert_eq!(weekdays_of(preset(4)), [0, 1, 3, 4]);
        assert_eq!(weekdays_of(preset(9)).len(), 7);
    }

    #[test]
    fn a_change_never_rewrites_the_past() {
        let mut promise = promise(0b1);
        promise.changes.push(Change { from: plus(MONDAY, 1), weekdays: 0b10, time: None });
        assert!(promise.promised(MONDAY));
        assert!(promise.promised(plus(MONDAY, 1)));
        assert!(!promise.promised(plus(MONDAY, 7)));
    }

    #[test]
    fn a_week_reads_done_missed_today_later_and_off() {
        use DayState::*;
        let promise = promise(0b001_1111);
        let days = studied(&[MONDAY, plus(MONDAY, 5)]);
        let states = promise.week_states(&days, plus(MONDAY, 2), None);
        assert_eq!(states, [Done, Missed, Today, Later, Later, Off, Off]);
        let joined = promise.week_states(&days, plus(MONDAY, 2), Some(plus(MONDAY, 2)));
        assert_eq!(joined[1], Off);
    }

    #[test]
    fn a_streak_skips_a_paused_week_and_ends_at_a_broken_one() {
        let mut promise = promise(0b1);
        promise.pause = Some((plus(MONDAY, -7), plus(MONDAY, -1)));
        let days = studied(&[plus(MONDAY, -14), plus(MONDAY, -21)]);
        assert_eq!(promise.week_streak(&days, MONDAY), 2);
        // The Mondays of September: 7, 14, 21, 28.
        assert_eq!(promise.month_misses(&days, date(2026, 9, 30), None), 4);
    }
}
