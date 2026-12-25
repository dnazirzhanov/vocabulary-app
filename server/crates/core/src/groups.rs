//! A group's report: where members stand against a deadline, and places by words learned. Places
//! are for games to come; no screen ranks anyone (ADR 0039).

use crate::days::{between, plus};
use jiff::civil::Date;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Done,
    OnTrack,
    Behind,
    NotStarted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Standing {
    pub status: Status,
    /// Words short of an even schedule.
    pub behind: i64,
}

/// A member against a deck's deadline (ADR 0030). Its words are due evenly from the day it was
/// given to the day before the deadline (that day is for review); a member is behind by what they
/// lack of the share up to yesterday, since today is still theirs. From the deadline on, anything
/// not met is behind.
pub fn standing(met: i64, total: i64, given_on: Date, due_on: Date, today: Date) -> Standing {
    if total > 0 && met >= total {
        return Standing { status: Status::Done, behind: 0 };
    }
    let expected = if today >= due_on {
        total
    } else {
        let days = between(given_on, given_on.max(plus(due_on, -1))) + 1;
        let over = between(given_on, today).clamp(0, days);
        (total * over + days - 1) / days
    };
    let behind = (expected - met).max(0);
    let status = match () {
        () if met == 0 => Status::NotStarted,
        () if behind > 0 => Status::Behind,
        () => Status::OnTrack,
    };
    Standing { status, behind }
}

/// What a place is decided by: words learned, then days studied; `None` for a member who answered
/// nothing. Equal scores share a place (1, 2, 2, 4).
pub fn places(scores: &[Option<(i64, usize)>]) -> Vec<Option<usize>> {
    let above = |score: &(i64, usize)| scores.iter().flatten().filter(|other| *other > score).count();
    scores.iter().map(|score| score.as_ref().map(|score| above(score) + 1)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn a_deadline_expects_an_even_share_of_the_days_over() {
        let (given, due) = (date(2026, 11, 2), date(2026, 11, 7));
        let on = |met, day| standing(met, 10, given, due, date(2026, 11, day));
        assert_eq!(on(0, 2), Standing { status: Status::NotStarted, behind: 0 });
        assert_eq!(on(2, 3), Standing { status: Status::OnTrack, behind: 0 });
        assert_eq!(on(2, 4), Standing { status: Status::Behind, behind: 2 });
        assert_eq!(on(9, 7), Standing { status: Status::Behind, behind: 1 });
        assert_eq!(on(10, 9), Standing { status: Status::Done, behind: 0 });
        // Given on its own deadline day: everything is due.
        assert_eq!(standing(0, 4, due, due, due).behind, 4);
    }

    #[test]
    fn equal_scores_share_a_place_and_the_idle_have_none() {
        let scores = [Some((5, 2)), Some((7, 1)), None, Some((5, 2)), Some((1, 1))];
        assert_eq!(places(&scores), [Some(2), Some(1), None, Some(2), Some(4)]);
    }
}
