"""An answer that failed on our side gets assessed after all (ADR 0102)."""

import uuid
from datetime import UTC, datetime, timedelta
from unittest.mock import MagicMock, patch

import httpx2
import openai
import pytest
from fastapi.testclient import TestClient
from sqlalchemy import update

from app.core.config import get_settings
from app.core.db import get_engine, get_sessionmaker
from app.models import SpeakingAudioAsset, SpeakingSession
from app.models.speaking import SpeakingJob
from app.services.speaking import jobs as jobs_svc
from app.services.speaking import recovery
from app.services.speaking.storage import get_storage
from app.services.speaking.transcription import (
    TranscriptionError,
    TranscriptResult,
    TranscriptWord,
    transcribe,
)
from app.workers import speaking_worker
from tests.test_speaking import _enable_speaking, _upload_session, as_

HEARD = TranscriptResult(
    transcript="I really like action films.",
    words=[
        TranscriptWord("I", 0, 200, 0.99),
        TranscriptWord("really", 200, 500, 0.98),
        TranscriptWord("like", 500, 800, 0.97),
        TranscriptWord("action", 800, 1200, 0.96),
        TranscriptWord("films", 1200, 1600, 0.95),
    ],
    duration_ms=1800,
    raw={"model": "whisper-1", "language": "en", "duration_s": 1.8, "word_count": 5},
)


def _uploaded(client: TestClient, who: str) -> str:
    """An uploaded answer whose job is the only one waiting (others' jobs are set aside)."""
    session_id = str(_upload_session(client, who)["id"])
    with get_sessionmaker()() as db:
        db.execute(
            update(SpeakingJob)
            .where(SpeakingJob.status == "pending")
            .where(SpeakingJob.session_id != uuid.UUID(session_id))
            .values(status="done")
        )
        db.commit()
    return session_id


def _work(whisper: object) -> None:
    """One turn of the worker, with Whisper answering `whisper` (a result or an error)."""
    side = {"side_effect": whisper} if isinstance(whisper, Exception) else {"return_value": whisper}
    with patch("app.services.speaking.orchestration.transcribe", **side):
        assert speaking_worker._process_one(
            get_engine(), get_storage(get_settings()), "test-worker", "", None, "westeurope"
        )


def _job(session_id: str) -> SpeakingJob:
    with get_sessionmaker()() as db:
        job = jobs_svc.by_session(db, uuid.UUID(session_id), "assess")
        assert job is not None
        db.expunge(job)
        return job


def _due_now(session_id: str) -> None:
    """Skip the queue's wait before the next attempt."""
    with get_sessionmaker()() as db:
        db.execute(
            update(SpeakingJob)
            .where(SpeakingJob.session_id == uuid.UUID(session_id))
            .values(not_before=datetime.now(UTC) - timedelta(seconds=1))
        )
        db.commit()


def test_a_refused_key_fails_the_answer_but_it_can_be_assessed_again(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _enable_speaking(monkeypatch)
    session_id = _uploaded(client, "rina")
    _work(TranscriptionError("auth_failed", "expired"))

    failed = client.get(f"/api/speaking/sessions/{session_id}", headers=as_("rina")).json()
    assert failed["status"] == "failed"
    assert failed["failure_reason"] == "transcription_failed:auth_failed"
    assert failed["can_retry"] is True
    assert failed["audio"] is not None  # the recording is kept

    # The key fixed, the learner asks again: the same recording, back in the queue.
    again = client.post(f"/api/speaking/sessions/{session_id}/retry", headers=as_("rina"))
    assert again.status_code == 200, again.text
    assert again.json()["status"] == "uploaded"
    assert again.json()["can_retry"] is False
    job = _job(session_id)
    assert (job.status, job.attempts) == ("pending", 0)

    _work(HEARD)
    done = client.get(f"/api/speaking/sessions/{session_id}", headers=as_("rina")).json()
    assert done["status"] == "done"
    assert done["assessment"]["transcript"] == "I really like action films."

    # Assessed now: not again.
    twice = client.post(f"/api/speaking/sessions/{session_id}/retry", headers=as_("rina"))
    assert twice.status_code == 409
    assert twice.json()["error"]["code"] == "session_not_retryable"


def test_a_passing_refusal_is_retried_by_the_queue_before_the_answer_fails(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _enable_speaking(monkeypatch)
    session_id = _uploaded(client, "timur")
    busy = TranscriptionError("rate_limited", "429")

    _work(busy)
    job = _job(session_id)
    assert (job.status, job.attempts) == ("pending", 1)
    assert job.not_before > datetime.now(UTC)  # waits before the next try
    still = client.get(f"/api/speaking/sessions/{session_id}", headers=as_("timur")).json()
    assert still["status"] == "uploaded"  # not failed: the learner keeps waiting

    for _ in range(jobs_svc.MAX_ATTEMPTS - 1):
        _due_now(session_id)
        _work(busy)
    failed = client.get(f"/api/speaking/sessions/{session_id}", headers=as_("timur")).json()
    assert failed["status"] == "failed"
    assert failed["failure_reason"] == "transcription_failed:rate_limited"
    assert failed["can_retry"] is True


def test_a_passing_refusal_that_passes_gives_the_feedback(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _enable_speaking(monkeypatch)
    session_id = _uploaded(client, "ulan")
    _work(TranscriptionError("connection_error", "down"))
    _due_now(session_id)
    _work(HEARD)
    done = client.get(f"/api/speaking/sessions/{session_id}", headers=as_("ulan")).json()
    assert done["status"] == "done" and done["assessment"] is not None


def test_a_recording_whisper_refuses_is_the_recordings_fault_and_not_retried(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _enable_speaking(monkeypatch)
    session_id = _uploaded(client, "vera")
    _work(TranscriptionError("audio_rejected", "400"))
    failed = client.get(f"/api/speaking/sessions/{session_id}", headers=as_("vera")).json()
    assert failed["status"] == "failed"
    assert failed["can_retry"] is False
    refused = client.post(f"/api/speaking/sessions/{session_id}/retry", headers=as_("vera"))
    assert refused.status_code == 409


def test_only_the_owner_retries_and_not_once_the_recording_is_deleted(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _enable_speaking(monkeypatch)
    session_id = _uploaded(client, "wanda")
    _work(TranscriptionError("auth_failed", "expired"))
    other = client.post(f"/api/speaking/sessions/{session_id}/retry", headers=as_("xenia"))
    assert other.status_code == 404

    with get_sessionmaker()() as db:
        db.execute(
            update(SpeakingAudioAsset)
            .where(SpeakingAudioAsset.session_id == uuid.UUID(session_id))
            .values(deleted_at=datetime.now(UTC))
        )
        db.commit()
    gone = client.post(f"/api/speaking/sessions/{session_id}/retry", headers=as_("wanda"))
    assert gone.status_code == 409


def test_the_worker_starting_requeues_recent_answers_failed_on_our_side(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _enable_speaking(monkeypatch)
    recent = _uploaded(client, "yana")
    _work(TranscriptionError("auth_failed", "expired"))
    old = _uploaded(client, "yana")
    _work(TranscriptionError("auth_failed", "expired"))
    theirs = _uploaded(client, "yana")
    _work(TranscriptionError("audio_rejected", "400"))
    with get_sessionmaker()() as db:
        db.execute(
            update(SpeakingSession)
            .where(SpeakingSession.id == uuid.UUID(old))
            .values(started_at=datetime.now(UTC) - recovery.RECOVER_WITHIN - timedelta(hours=1))
        )
        db.commit()

    assert speaking_worker.recover(get_engine()) >= 1

    status = {
        name: client.get(f"/api/speaking/sessions/{sid}", headers=as_("yana")).json()["status"]
        for name, sid in [("recent", recent), ("old", old), ("theirs", theirs)]
    }
    assert status == {"recent": "uploaded", "old": "failed", "theirs": "failed"}
    assert _job(recent).status == "pending"


def test_which_failures_are_ours() -> None:
    assert recovery.ours("transcription_failed:auth_failed")
    assert recovery.ours("transcription_failed:rate_limited")
    assert recovery.ours("transcription_failed:api_error")
    assert recovery.ours("transcription_failed:connection_error")
    assert recovery.ours("transcription_error:TimeoutError")
    assert recovery.ours("worker_error")
    assert not recovery.ours("transcription_failed:audio_rejected")
    assert not recovery.ours("transcription_failed:no_speech")
    assert not recovery.ours("audio_deleted")
    assert not recovery.ours("deleted_by_user")
    assert not recovery.ours(None)


def _status_error(cls: type[openai.APIStatusError], code: int) -> openai.APIStatusError:
    response = httpx2.Response(code, request=httpx2.Request("POST", "https://api.openai.com/x"))
    return cls("refused", response=response, body=None)


@pytest.mark.parametrize(
    ("error", "code"),
    [
        (_status_error(openai.AuthenticationError, 401), "auth_failed"),
        (_status_error(openai.PermissionDeniedError, 403), "auth_failed"),
        (_status_error(openai.RateLimitError, 429), "rate_limited"),
        (_status_error(openai.InternalServerError, 503), "api_error"),
        (_status_error(openai.BadRequestError, 400), "audio_rejected"),
    ],
)
def test_whispers_refusals_say_whose_fault_it_is(error: Exception, code: str) -> None:
    client = MagicMock()
    client.audio.transcriptions.create.side_effect = error
    with patch("openai.OpenAI", return_value=client), pytest.raises(TranscriptionError) as raised:
        transcribe(b"x", "audio/webm", "k")
    assert raised.value.code == code
