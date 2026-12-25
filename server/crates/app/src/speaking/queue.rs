//! Recorded answers waiting to be assessed: rows in `speaking_jobs`, one an answer, so nothing is
//! lost when a server stops. The process that takes the recordings is told at once of a new one
//! ([`App::waiting`]); it also looks now and then, for the ones due again.
//!
//! What passes by itself (a service busy or down) is tried again, later each time. An answer that
//! failed on our side keeps its recording and can be assessed again (ADR 0102): by the learner, and
//! by the server when it starts, which it does after every change of a key.

use super::assess::{self, Answer, Outcome};
use jiff::Timestamp;
use slovar_kit::{App, At, Db, Result, log, record};
use std::time::Duration;
use uuid::Uuid;

const MOST_ATTEMPTS: i32 = 3;
/// How often the database is asked while nothing is happening.
const LOOKS: Duration = Duration::from_secs(20);
/// An assessment takes a minute or two; one under way longer was cut short with its server.
const LOST: &str = "10 minutes";
const WORKER_ERROR: &str = "worker_error";

/// Whether an answer failed for a reason on our side, not the recording's.
pub fn ours(reason: Option<&str>) -> bool {
    let Some(reason) = reason else { return false };
    reason == WORKER_ERROR
        || reason.starts_with("transcription_error:")
        || matches!(
            reason.strip_prefix("transcription_failed:"),
            Some("auth_failed" | "rate_limited" | "api_error" | "connection_error")
        )
}

/// The same in SQL, for `s`: failed on our side, the recording kept, never assessed.
macro_rules! again {
    ($which:literal) => {
        concat!(
            "WITH again AS (
                UPDATE speaking_sessions s SET status = 'uploaded', failure_reason = NULL, completed_at = NULL
                WHERE s.status = 'failed' AND ",
            $which,
            " AND (s.failure_reason = 'worker_error' OR s.failure_reason LIKE 'transcription\\_error:%'
                    OR s.failure_reason IN ('transcription_failed:auth_failed', 'transcription_failed:rate_limited',
                        'transcription_failed:api_error', 'transcription_failed:connection_error'))
                AND EXISTS (SELECT 1 FROM speaking_audio_assets WHERE session_id = s.id AND deleted_at IS NULL)
                AND NOT EXISTS (SELECT 1 FROM speaking_assessments WHERE session_id = s.id)
                RETURNING s.id
            ) INSERT INTO speaking_jobs AS j (id, session_id, kind, status, not_before)
            SELECT gen_random_uuid(), id, 'assess', 'pending', $2::timestamptz FROM again
            ON CONFLICT (session_id, kind) DO UPDATE SET status = 'pending', attempts = 0,
                not_before = excluded.not_before, claimed_at = NULL, claimed_by = NULL"
        )
    };
}

/// One answer back in the queue as if just recorded; 0 when it can't be.
pub async fn again(db: &Db, session: Uuid, now: At) -> Result<u64> {
    db.run(again!("s.id = $1"), &[&session, &now]).await
}

/// Every such answer of the last two weeks: past that, the learner has long moved on.
pub async fn recover(db: &Db, now: At) -> Result<u64> {
    let since = At(now.0 - jiff::SignedDuration::from_hours(14 * 24));
    db.run(again!("s.started_at >= $1"), &[&since, &now]).await
}

record! {
    pub struct Job {
        id: Uuid,
        attempts: i32,
        session_id: Uuid,
        exercise_type: String,
        question_id: String,
        audio_id: Option<Uuid>,
        storage_path: Option<String>,
        mime_type: Option<String>,
    }
}

/// The next one due, and all it needs, taken so that nobody else takes it.
async fn take(app: &App, now: Timestamp, only: Option<Uuid>) -> Result<Option<Job>> {
    let sql = format!(
        "WITH next AS (
            SELECT id FROM speaking_jobs WHERE kind = 'assess' AND (($2::uuid IS NULL AND status = 'pending'
                AND not_before <= $1) OR ($2::uuid IS NULL AND status = 'claimed'
                AND claimed_at < $1::timestamptz - interval '{LOST}') OR id = $2)
            ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED
        ), taken AS (
            UPDATE speaking_jobs j SET status = 'claimed', claimed_at = $1, attempts = attempts + 1
            FROM next WHERE j.id = next.id RETURNING j.id, j.attempts, j.session_id
        ) SELECT t.*, s.exercise_type, s.question_id, a.id AS audio_id, a.storage_path, a.mime_type
        FROM taken t JOIN speaking_sessions s ON s.id = t.session_id
        LEFT JOIN speaking_audio_assets a ON a.session_id = s.id AND a.deleted_at IS NULL LIMIT 1"
    );
    app.db().await?.first(&sql, &[&At(now), &only]).await
}

/// Assesses the next answer due; `false` when none is.
pub async fn work(app: &App, now: Timestamp, only: Option<Uuid>) -> Result<bool> {
    let Some(job) = take(app, now, only).await? else { return Ok(false) };
    let started = std::time::Instant::now();
    let answer = job.audio_id.zip(job.storage_path.as_deref()).map(|(audio_id, path)| Answer {
        audio_id,
        path,
        kind: job.mime_type.as_deref().unwrap_or("audio/webm"),
        exercise: &job.exercise_type,
        question: &job.question_id,
    });
    let outcome = match answer {
        // It ended its server each time.
        _ if job.attempts > MOST_ATTEMPTS => Ok(Outcome::Failed(WORKER_ERROR.to_owned())),
        Some(answer) => assess::assess(app, &answer).await,
        None => Ok(Outcome::Failed("audio_deleted".to_owned())),
    };
    let db = app.db().await?;
    let (how, reason) = match outcome {
        Ok(Outcome::Done(found)) => {
            assess::keep(&db, job.id, job.session_id, &found, At(now)).await?;
            ("done", String::new())
        }
        Ok(Outcome::Failed(reason)) => {
            fail(&db, &job, &reason, &reason, "done", now).await?;
            ("failed", reason)
        }
        Ok(Outcome::Busy(reason)) => (try_later(&db, &job, &reason, &reason, now).await?, reason),
        Err(error) => {
            let detail = error.detail();
            (try_later(&db, &job, WORKER_ERROR, &detail, now).await?, detail)
        }
    };
    let seconds = started.elapsed().as_secs();
    let fields = [("session", job.session_id.to_string().into()), ("outcome", how.into()), ("seconds", seconds.into())];
    match how {
        "done" => log::info("a spoken answer was assessed", &fields),
        _ => log::warn(
            "a spoken answer was not assessed",
            &[&fields[..], &[("reason", reason.into()), ("attempt", job.attempts.into())]].concat(),
        ),
    }
    Ok(true)
}

/// Twice more, half a minute and a minute later; then the answer fails.
async fn try_later(db: &Db, job: &Job, reason: &str, detail: &str, now: Timestamp) -> Result<&'static str> {
    if job.attempts >= MOST_ATTEMPTS {
        fail(db, job, reason, detail, "failed", now).await?;
        return Ok("failed");
    }
    const LATER: &str = "UPDATE speaking_jobs SET status = 'pending', not_before = $2, last_error = left($3, 2000),
        claimed_at = NULL, claimed_by = NULL WHERE id = $1";
    let waits = jiff::SignedDuration::from_secs(30 << (job.attempts - 1).clamp(0, 4));
    // From the moment it failed, not the one it was taken at.
    db.run(LATER, &[&job.id, &At(now.max(Timestamp::now()) + waits), &detail]).await?;
    Ok("waits")
}

async fn fail(db: &Db, job: &Job, reason: &str, detail: &str, status: &str, now: Timestamp) -> Result<()> {
    // Deleted meanwhile: that is what stays said of it.
    const FAILED: &str = "WITH job AS (UPDATE speaking_jobs SET status = $3, last_error = left($4, 2000) WHERE id = $1)
        UPDATE speaking_sessions SET status = 'failed', failure_reason = left($5, 64), completed_at = $6
        WHERE id = $2 AND status NOT IN ('done', 'failed')";
    db.run(FAILED, &[&job.id, &job.session_id, &status, &detail, &reason, &At(now)]).await?;
    Ok(())
}

/// For as long as the server runs: whoever is free takes the next answer.
pub async fn keep_working(app: App) {
    let hands = app.settings().speaking_at_once;
    if hands == 0 {
        return;
    }
    match async { recover(&app.db().await?, At(Timestamp::now())).await }.await {
        Ok(0) => {}
        Ok(count) => log::info("answers that failed on our side are assessed again", &[("count", count.into())]),
        Err(error) => log::error("failed answers could not be looked up", &[("detail", error.detail().into())]),
    }
    for _ in 0..hands {
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                let worked = work(&app, Timestamp::now(), None).await;
                if let Err(error) = &worked {
                    log::error("the queue of answers could not be read", &[("detail", error.detail().into())]);
                }
                if !matches!(worked, Ok(true)) {
                    _ = tokio::time::timeout(LOOKS, app.waiting.notified()).await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::ours;

    #[test]
    fn a_recordings_own_fault_is_not_ours() {
        for reason in ["auth_failed", "rate_limited", "api_error", "connection_error"] {
            assert!(ours(Some(&format!("transcription_failed:{reason}"))));
        }
        assert!(ours(Some("worker_error")) && ours(Some("transcription_error:shape")));
        for reason in ["transcription_failed:audio_rejected", "audio_deleted", "deleted_by_user"] {
            assert!(!ours(Some(reason)), "{reason}");
        }
        assert!(!ours(None));
    }
}
