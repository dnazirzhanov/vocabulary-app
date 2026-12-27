"""An answer that failed on our side gets assessed after all (ADR 0102).

On 23 December 2026 the OpenAI key expired: a learner's 62-second answer was marked failed at once,
the screen showed nothing, and nothing ever tried again, though the recording was kept. Now:

- a passing refusal (too many requests, the service down, no connection) is retried by the queue
  (`ServiceBusy`, with its backoff);
- an answer failed on our side (`ours`) keeps its recording and can be assessed again: by the
  learner («Оценить снова», `retry`), and by the worker when it starts (`requeue_recent`), which it
  does after every deploy and every change of a secret, so fixing a key brings the answers back.

A failure of the learner's own recording (no speech, a file the service refuses) is not ours: a new
recording is the remedy, and the learner is told so.
"""

from __future__ import annotations

from datetime import datetime, timedelta

from sqlalchemy import select
from sqlalchemy.orm import Session

from app.models import SpeakingAudioAsset, SpeakingSession
from app.models.speaking import SpeakingAssessment
from app.services.speaking import jobs as jobs_svc

# Whisper's refusals that say nothing about the recording.
SERVICE_CODES = frozenset({"auth_failed", "rate_limited", "api_error", "connection_error"})
# The ones that pass by themselves, worth the queue's retries; a refused key is not.
PASSING_CODES = frozenset({"rate_limited", "api_error", "connection_error"})
WORKER_ERROR = "worker_error"
# How far back the worker looks when it starts: past that, the learner has long moved on.
RECOVER_WITHIN = timedelta(days=14)


class ServiceBusy(RuntimeError):
    """A passing refusal: the queue retries the job; if it never passes, the session fails with
    `reason`, which is ours."""

    def __init__(self, reason: str):
        super().__init__(reason)
        self.reason = reason


def ours(reason: str | None) -> bool:
    """Whether a session failed for a reason on our side, not the recording's."""
    if not reason:
        return False
    if reason == WORKER_ERROR or reason.startswith("transcription_error:"):
        return True
    kind, _, code = reason.partition(":")
    return kind == "transcription_failed" and code in SERVICE_CODES


def recoverable(db: Session, session: SpeakingSession) -> bool:
    """Failed on our side, its recording still kept, and never assessed."""
    if session.status != "failed" or not ours(session.failure_reason):
        return False
    audio = db.scalar(
        select(SpeakingAudioAsset.id)
        .where(SpeakingAudioAsset.session_id == session.id)
        .where(SpeakingAudioAsset.deleted_at.is_(None))
    )
    assessed = db.scalar(
        select(SpeakingAssessment.id).where(SpeakingAssessment.session_id == session.id)
    )
    return audio is not None and assessed is None


def requeue(db: Session, session: SpeakingSession, now: datetime) -> None:
    """Back in the queue as if just uploaded, its job's attempts counted afresh."""
    session.status = "uploaded"
    session.failure_reason = None
    session.completed_at = None
    job = jobs_svc.by_session(db, session.id, "assess")
    if job is None:
        jobs_svc.enqueue(db, session.id, "assess")
        return
    job.status = "pending"
    job.attempts = 0
    job.not_before = now
    job.claimed_at = None
    job.claimed_by = None


def requeue_recent(db: Session, now: datetime) -> int:
    """Every recoverable answer of the last `RECOVER_WITHIN`, back in the queue. The caller
    commits. Returns how many."""
    failed = db.scalars(
        select(SpeakingSession)
        .where(SpeakingSession.status == "failed")
        .where(SpeakingSession.started_at >= now - RECOVER_WITHIN)
    ).all()
    count = 0
    for session in failed:
        if recoverable(db, session):
            requeue(db, session, now)
            count += 1
    return count
