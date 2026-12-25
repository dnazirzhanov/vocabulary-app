//! The learner's days. The only place a time zone turns a moment into a day.

use jiff::civil::{Date, time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ToSpan};

/// Anki's «next day starts at»: a late-night session still counts as the evening before.
const DAY_STARTS_AT: i8 = 4;

/// The calendar day of `moment` in `zone`.
pub fn local_date(moment: Timestamp, zone: &TimeZone) -> Date {
    zone.to_datetime(moment).date()
}

/// The scheduling day: it starts at 4 AM on the learner's clock.
pub fn study_day(moment: Timestamp, zone: &TimeZone) -> Date {
    let shift: Span = i64::from(DAY_STARTS_AT).hours();
    zone.to_datetime(moment).saturating_sub(shift).date()
}

/// When a scheduling day starts.
pub fn day_start(day: Date, zone: &TimeZone) -> Timestamp {
    moment_at(day, DAY_STARTS_AT, zone)
}

/// `[start, end)` of a calendar day; a day the clocks change is 23 or 25 hours long.
pub fn day_bounds(day: Date, zone: &TimeZone) -> (Timestamp, Timestamp) {
    (moment_at(day, 0, zone), moment_at(plus(day, 1), 0, zone))
}

/// Midnight at the start of `day`.
pub fn midnight(day: Date, zone: &TimeZone) -> Timestamp {
    moment_at(day, 0, zone)
}

/// An hour the clocks skip becomes the hour after; one they repeat, its first showing.
fn moment_at(day: Date, hour: i8, zone: &TimeZone) -> Timestamp {
    zone.to_timestamp(day.to_datetime(time(hour, 0, 0, 0)))
        .unwrap_or(Timestamp::MAX)
}

pub fn plus(day: Date, days: i64) -> Date {
    day.saturating_add(days.days())
}

/// Whole days from `from` to `to`.
pub fn between(from: Date, to: Date) -> i64 {
    to.since(from).map_or(0, |span| i64::from(span.get_days()))
}

/// Monday to Sunday of the week holding `day`.
pub fn week_of(day: Date) -> [Date; 7] {
    let monday = plus(day, -i64::from(day.weekday().to_monday_zero_offset()));
    std::array::from_fn(|n| plus(monday, n as i64))
}

/// A zone by its IANA name; `None` for one that doesn't exist (untrusted input).
pub fn zone(name: &str) -> Option<TimeZone> {
    if name.is_empty() || name.len() > 64 {
        return None;
    }
    TimeZone::get(name).ok()
}
