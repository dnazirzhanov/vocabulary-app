//! Keeps the database small (ADR 0044). Answers and lesson plans are by far its largest part, and
//! nothing reads them once they are old, so finished lessons give them up. What the screens still
//! need is kept first: a word's first recall is on its progress, and each day's totals go to
//! `study_day_totals`. A lesson's own row stays, for the deck it started and the promise.

use crate::sync;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use slovar_core::days::{local_date, plus};
use slovar_kit::{App, At, Db, Result};
use std::time::{Duration, Instant};

/// Longer than anything reads answers for: the recall rate is the furthest back (30 days).
const KEEP_ANSWERS: SignedDuration = SignedDuration::from_hours(24 * 35);
const KEEP_DAY_TOTALS: i64 = crate::promise::HISTORY_DAYS + 35;
const BATCH: i64 = 500;

#[derive(Serialize)]
pub struct Cleaned {
    lessons: i64,
    answers: i64,
    finished: bool,
}

/// One statement: totals are written and answers removed together, or neither.
const ONE_BATCH: &str = "WITH old AS (
        SELECT id FROM learning_sessions WHERE completed_at < $1 AND plan <> '[]'::jsonb
        LIMIT $2 FOR UPDATE SKIP LOCKED),
    gone AS (DELETE FROM review_attempts r USING old WHERE r.session_id = old.id RETURNING r.user_id, r.answered_at),
    kept AS (
        INSERT INTO study_day_totals AS t (user_id, day, answers, finished)
        SELECT g.user_id, (g.answered_at AT TIME ZONE coalesce(u.time_zone, 'UTC'))::date, count(*), true
        FROM gone g JOIN users u ON u.id = g.user_id GROUP BY 1, 2
        ON CONFLICT (user_id, day) DO UPDATE SET answers = t.answers + excluded.answers, finished = true),
    emptied AS (UPDATE learning_sessions s SET plan = '[]'::jsonb FROM old WHERE s.id = old.id)
    SELECT (SELECT count(*) FROM old), (SELECT count(*) FROM gone)";

/// Safe to run at any time and to stop halfway. Unfinished lessons are left alone: they can still
/// be resumed, and their answers are what says a deck was started.
pub async fn clean_up(app: &App, db: &Db, now: Timestamp) -> Result<Cleaned> {
    let started = Instant::now();
    let longest = Duration::from_secs(app.settings().scheduled_work_seconds);
    let before = At(now - KEEP_ANSWERS);
    let mut cleaned = Cleaned { lessons: 0, answers: 0, finished: false };
    loop {
        let row = db.one(ONE_BATCH, &[&before, &BATCH]).await?;
        let lessons: i64 = row.try_get(0)?;
        cleaned.lessons += lessons;
        cleaned.answers += row.try_get::<_, i64>(1)?;
        if lessons < BATCH {
            break;
        }
        if started.elapsed() > longest {
            return Ok(cleaned);
        }
    }
    let oldest = plus(local_date(now, &jiff::tz::TimeZone::UTC), -KEEP_DAY_TOTALS);
    db.run("DELETE FROM study_day_totals WHERE day < $1", &[&oldest]).await?;
    // Practice is unlimited, so it can't stay for ever as a test's results do (ADR 0046).
    db.run("DELETE FROM test_attempts WHERE kind = 'practice' AND started_at < $1", &[&before]).await?;
    // Sync's memory of deletions and applied changes: a device away longer pulls everything.
    sync::forget_old(db, now).await?;
    app.limits.tidy();
    cleaned.finished = true;
    Ok(cleaned)
}
