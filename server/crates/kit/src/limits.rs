//! Small per-learner limits, kept in the process: one server (ADR 0044). They stop floods and
//! bound what paid services cost; a repeated answer is already harmless.

use crate::error::{Error, Result};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const MINUTE: Duration = Duration::from_secs(60);
pub const HOUR: Duration = Duration::from_secs(3600);
pub const DAY: Duration = Duration::from_secs(24 * 3600);

/// One limit: what is counted, over how long, and how a refusal reads.
pub struct Limit {
    pub name: &'static str,
    pub window: Duration,
    pub code: &'static str,
    pub message: &'static str,
}

#[derive(Default)]
pub struct Limits(Mutex<HashMap<(&'static str, Uuid), VecDeque<Instant>>>);

impl Limits {
    /// Counts one more, or refuses with 429.
    pub fn count(&self, limit: &Limit, user: Uuid, most: usize) -> Result<()> {
        let now = Instant::now();
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let times = recent.entry((limit.name, user)).or_default();
        while times.front().is_some_and(|first| now.duration_since(*first) > limit.window) {
            times.pop_front();
        }
        if times.len() >= most {
            return Err(Error::new(429, limit.code, limit.message));
        }
        times.push_back(now);
        Ok(())
    }

    pub fn used(&self, limit: &Limit, user: Uuid) -> usize {
        let now = Instant::now();
        let recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let within =
            |times: &VecDeque<Instant>| times.iter().filter(|t| now.duration_since(**t) <= limit.window).count();
        recent.get(&(limit.name, user)).map_or(0, within)
    }

    /// Drops what no longer counts, so a day's visitors don't stay in memory. Run hourly.
    pub fn tidy(&self) {
        let now = Instant::now();
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|_, times| times.back().is_some_and(|last| now.duration_since(*last) <= DAY));
        recent.shrink_to_fit();
    }

    pub fn reset(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}
