//! The study rules (FSRS schedule, lesson queue, pace, spelling ladder, the learner's days).
//!
//! Nothing here reads a clock, a database or the network: the moment and the learner's zone are
//! always passed in. `web/src/study` is the same engine on the device; both are proven against
//! `web/src/study/vectors.json` (`tests/vectors.rs`).

pub mod cards;
pub mod coach;
pub mod days;
pub mod fsrs;
pub mod groups;
pub mod ladder;
pub mod lesson;
pub mod names;
pub mod pace;
pub mod promise;
pub mod reading;
pub mod speech;
pub mod spelling;

/// `value` to this many decimals: the nearest to what it really is. Multiplying first would make
/// 0.15, which is a little less than that, a tie, and round it up.
pub fn rounded(value: f64, decimals: usize) -> f64 {
    format!("{value:.decimals$}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_number_is_rounded_as_it_is_not_as_it_is_written() {
        assert_eq!([0.15, 0.25, 2.675, 33.333].map(|n| super::rounded(n, 1)), [0.1, 0.2, 2.7, 33.3]);
        assert_eq!(super::rounded(2.675, 2), 2.67);
    }
}
