"""What only the Rust server can be asked: how many times a request waits for the database, and
faults the Python tests make by replacing a function (tests/rust_exempt.txt)."""

from datetime import UTC, datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from uuid import uuid4

import pytest
from fastapi.testclient import TestClient
from sqlalchemy import text
from sqlalchemy.orm import Session

from app.core.config import get_settings
from app.core.db import get_engine
from app.services.speaking import orchestration as pipeline
from app.services.speaking.transcription import TranscriptResult
from app.workers import speaking_worker
from tests import rust_server
from tests import test_speaking as speaking
from tests import test_study_sync as device
from tests import test_sync_api as offline
from tests.support import rate

pytestmark = pytest.mark.rust_server


def test_a_full_deck_takes_no_card_offline_either(client: TestClient, db: Session) -> None:
    deck, _, ops = offline.offline_deck(2)
    assert [s for s, _ in offline.push(client, ops)] == ["applied"] * 3
    db.execute(
        text(
            "WITH made AS (INSERT INTO words (id, headword, pos, translation, also_accept, example,"
            " example_translation, owner_deck_id) SELECT 't-' || n, 'filler', 'noun', 'x', '{}',"
            " 'x', '', :deck FROM generate_series(3, 500) n RETURNING id)"
            " INSERT INTO deck_words (deck_id, word_id, position)"
            " SELECT :deck, id, 2 + row_number() OVER () FROM made"
        ),
        {"deck": deck},
    )
    db.commit()
    more = offline.op(
        "card.create", deck_id=deck, word_id=offline.word_id(), card=offline.card("tide")
    )
    [(status, result)] = offline.push(client, [more])
    assert (status, result["code"]) == ("rejected", "deck_full")


def test_a_fault_of_ours_refuses_one_answer_only(client: TestClient, db: Session) -> None:
    """The database refuses one answer for a reason nobody foresaw: it is refused, the others are
    applied, and the device is never left sending it for good."""
    start = device.DAY0
    phone, session = uuid4(), uuid4()
    words = device.fetch_pack(client, "ben", phone, start).json()["decks"][0]["word_ids"][:3]
    ops = [
        device.answer(phone, session, f"c{n}", word, start + timedelta(seconds=n), rate(), new=True)
        for n, word in enumerate(words, start=1)
    ]
    db.execute(
        text(
            "ALTER TABLE review_attempts ADD CONSTRAINT a_bug CHECK (exercise_id <> 'c2') NOT VALID"
        )
    )
    db.commit()
    try:
        results = device.push(client, "ben", ops, start + timedelta(minutes=1))
    finally:
        db.execute(text("ALTER TABLE review_attempts DROP CONSTRAINT a_bug"))
        db.commit()
    assert results == [("applied", None), ("rejected", "server_error"), ("applied", None)]


def test_at_most_fifty_exercises_of_ones_own(client: TestClient, db: Session) -> None:
    body = {
        "youtube_id": "dQw4w9WgXcQ",
        "title": "Mine",
        "clip_start_ms": 0,
        "clip_end_ms": 9000,
        "sentences": [{"start_ms": 0, "end_ms": 2000, "text": "Hello there."}],
    }
    first = client.post("/api/shadowing/exercises", json=body).json()
    db.execute(
        text(
            """INSERT INTO shadowing_exercises (id, slug, title, description, difficulty,
                   duration_ms, transcript, created_by)
               SELECT gen_random_uuid(), 'yt-' || n, 'More', '', 'beginner', 9000, '', created_by
               FROM shadowing_exercises, generate_series(1, 49) n WHERE id = :id"""
        ),
        {"id": first["id"]},
    )
    db.commit()
    refused = client.post("/api/shadowing/exercises", json=body)
    assert (refused.status_code, refused.json()["error"]["code"]) == (409, "too_many_exercises")
    # One put away makes room again.
    client.delete(f"/api/shadowing/exercises/{first['id']}")
    assert client.post("/api/shadowing/exercises", json=body).status_code == 201


def _work(azure: str | None = None) -> bool:
    return speaking_worker._process_one(get_engine(), None, "", "key", azure, "")  # type: ignore[arg-type]


def test_an_answer_is_assessed_from_the_recording_to_the_feedback(
    client: TestClient, db: Session, monkeypatch: pytest.MonkeyPatch
) -> None:
    speaking._enable_speaking(monkeypatch)
    db.execute(text("DELETE FROM speaking_jobs"))
    db.commit()
    session = speaking._upload_session(client, "alex")["id"]
    words = speaking._words_of("I think um that the best place " * 9, wpm=110)
    said = " ".join(w.word for w in words)
    heard = TranscriptResult(said, words, words[-1].end_ms + 100, {})

    def answers(**answer: object) -> object:
        return lambda *_: SimpleNamespace(as_dict=lambda: answer)

    remark = {"category": "grammar", "severity": "minor", "explanation": "Say it once."}
    wrong = {"original": "um that", "corrected": "that", "explanation": "No.", "category": "VERB"}
    invented = wrong | {"original": "never said"}
    texts: list[str] = []

    def azure(wav: bytes, reference: str) -> object:
        assert wav[:4] == b"RIFF"
        texts.append(reference)
        return speaking._make_pron_result(word_count=3)

    for name, stand_in in {
        "transcribe": lambda *_: heard,
        "assess_free_speech": azure,
        "check_grammar_llm": answers(errors=[wrong, invented], score=85),
        "assess_coherence": answers(score=120, justification="On topic."),
        "find_vocabulary_evidence": answers(misused=[]),
        "generate_feedback": answers(summary="Good.", items=[remark, {"category": "mood"}]),
    }.items():
        monkeypatch.setattr(pipeline, name, stand_in)
    assert _work(azure="key")
    found = client.get(f"/api/speaking/sessions/{session}", headers=speaking.as_("alex")).json()
    assert found["status"] == "done"
    assessment = found["assessment"]
    assert (assessment["grammar_score"], assessment["coherence_score"]) == (85.0, 100.0)
    assert assessment["pronunciation_score"] == pytest.approx(83.0, abs=0.1)
    assert [item["explanation"] for item in assessment["feedback_items"]] == ["Say it once."]
    assert len(texts) == assessment["evidence"]["azure_pa"]["pieces"] > 0
    assert not any("um" in reference.split() for reference in texts)
    evidence = assessment["evidence"]
    assert evidence["grammar"]["error_count"] == 1  # the one never said is left out
    assert evidence["fluency"]["filled_pauses"] == 9
    listed = client.get("/api/speaking/sessions", headers=speaking.as_("alex")).json()
    assert listed[0]["overall_score"] == assessment["overall_score"]
    assert not _work()  # nothing more to do


def test_an_answer_cut_short_with_its_server_is_taken_again_and_not_for_ever(
    client: TestClient, db: Session, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The worker died in the middle: its row stayed «claimed», and the learner waited for good."""
    speaking._enable_speaking(monkeypatch)
    db.execute(text("DELETE FROM speaking_jobs"))
    db.commit()
    session = speaking._upload_session(client, "bela")["id"]

    def died(attempts: int, minutes: int) -> None:
        sent = {"n": attempts, "at": datetime.now(UTC) - timedelta(minutes=minutes)}
        db.execute(
            text("UPDATE speaking_jobs SET status = 'claimed', attempts = :n, claimed_at = :at"),
            sent,
        )
        db.commit()

    died(attempts=1, minutes=5)
    assert not _work()  # may still be under way
    died(attempts=1, minutes=11)
    monkeypatch.setattr(
        pipeline, "transcribe", lambda *_: speaking._make_transcript_result(word_count=3)
    )
    assert _work()
    shown = client.get(f"/api/speaking/sessions/{session}", headers=speaking.as_("bela")).json()
    assert shown["status"] == "done"
    db.execute(text("DELETE FROM speaking_assessments"))
    db.execute(text("UPDATE speaking_sessions SET status = 'uploaded'"))
    died(attempts=3, minutes=11)
    assert _work()
    shown = client.get(f"/api/speaking/sessions/{session}", headers=speaking.as_("bela")).json()
    assert (shown["status"], shown["can_retry"]) == ("failed", True)


def test_an_account_takes_its_recordings_with_it(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    speaking._enable_speaking(monkeypatch)
    speaking._upload_session(client, "carl")
    kept = Path(get_settings().speaking_audio_dir)
    assert [path for path in kept.rglob("*") if path.is_file()]
    assert client.delete("/api/me", headers=speaking.as_("carl")).status_code == 204
    assert [path for path in kept.rglob("*") if path.is_file()] == []


def test_a_release_changes_nothing_the_second_time_and_takes_over_from_alembic(
    db: Session,
) -> None:
    words = "SELECT count(*), max(headword) FROM deck_words JOIN words ON id = word_id"
    before = db.execute(text(words)).one()
    db.commit()
    said = {line["message"]: line for line in rust_server.release()}
    assert said["the database is up to date"]["applied"] == 0
    assert db.execute(text(words)).one() == before

    # A database Alembic made is taken as having the first migration, if it has all of Alembic's.
    db.execute(text("DROP TABLE schema_migrations"))
    db.execute(text("CREATE TABLE alembic_version (version_num varchar(32))"))
    db.execute(text("ALTER TABLE alembic_version ENABLE ROW LEVEL SECURITY"))
    db.execute(text("INSERT INTO alembic_version VALUES ('a_version_of_long_ago')"))
    db.commit()
    with pytest.raises(AssertionError, match="alembic upgrade head"):
        rust_server.release()
    db.execute(text("UPDATE alembic_version SET version_num = 'a7b9c1d3e568'"))
    db.commit()
    assert rust_server.release()[0]["applied"] == 0
    db.execute(text("DROP TABLE alembic_version"))
    db.commit()
