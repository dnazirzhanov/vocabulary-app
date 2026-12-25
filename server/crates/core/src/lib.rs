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
