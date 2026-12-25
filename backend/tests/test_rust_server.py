"""What only the Rust server can be asked: how many times a request waits for the database, and
faults the Python tests make by replacing a function (tests/rust_exempt.txt)."""

import json
from datetime import UTC, datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from typing import Any, ClassVar
from uuid import uuid4
from zoneinfo import ZoneInfo

import openai
import psycopg
import pytest
from fastapi.testclient import TestClient
from sqlalchemy import select, text
from sqlalchemy.orm import Session

from app.core.config import get_settings
from app.core.db import get_engine
from app.models import ReadingAnswer, User
from app.services import mentor, mentor_metrics, mentor_tools
from app.services.reading import library_titles_with_level
from app.services.speaking import orchestration as pipeline
from app.services.speaking.transcription import TranscriptResult
from app.workers import speaking_worker
from tests import rust_server
from tests import test_reading_assignments as reading
from tests import test_speaking as speaking
from tests import test_study_sync as device
from tests import test_sync_api as offline
from tests.support import at, rate
from tests.test_decks_api import SETBACK, as_, class_group, learn, write_deck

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


def test_a_release_changes_nothing_the_second_time(db: Session) -> None:
    words = "SELECT count(*), max(headword) FROM deck_words JOIN words ON id = word_id"
    before = db.execute(text(words)).one()
    db.commit()
    said = {line["message"]: line for line in rust_server.release()}
    assert said["the database is up to date"]["applied"] == 0
    assert db.execute(text(words)).one() == before


def test_a_release_takes_over_the_database_alembic_made(db: Session) -> None:
    """It is taken as having the first migration, if it has all of Alembic's, and gets the rest."""
    ours = get_engine().url
    name = f"{ours.database}_taken_over"
    migrations = sorted((Path(__file__).parents[2] / "server/migrations").glob("*.sql"))
    with get_engine().connect().execution_options(isolation_level="AUTOCOMMIT") as admin:
        admin.execute(text(f'DROP DATABASE IF EXISTS "{name}"'))
        admin.execute(text(f'CREATE DATABASE "{name}"'))
        url = ours.set(database=name).render_as_string(hide_password=False)
        try:
            with psycopg.connect(url.replace("+psycopg", ""), autocommit=True) as made:
                made.execute(migrations[0].read_text())
                made.execute("CREATE TABLE alembic_version (version_num varchar(32))")
                made.execute("INSERT INTO alembic_version VALUES ('a_version_of_long_ago')")
                with pytest.raises(AssertionError, match="alembic upgrade head"):
                    rust_server.release(DATABASE_URL=url)
                made.execute("UPDATE alembic_version SET version_num = 'a7b9c1d3e568'")
                said = {line["message"]: line for line in rust_server.release(DATABASE_URL=url)}
            assert said["the database is up to date"]["applied"] == len(migrations) - 1
        finally:
            admin.execute(text(f'DROP DATABASE "{name}"'))


def test_a_question_without_options_is_open_however_that_was_kept(
    client: TestClient, db: Session
) -> None:
    """Python has kept «no options» as the database's nothing and as JSON's null."""
    given = reading.give(client, reading.group_of(client)["id"])
    assert given.status_code == 201, given.text
    for kept in ("'null'::jsonb", "NULL"):
        db.execute(text(f"UPDATE reading_questions SET options = {kept}"))  # noqa: S608
        db.commit()
        [one] = client.get("/api/reading-assignments", headers=reading.as_("masha")).json()
        assert {json.dumps(q["options"]) for q in one["questions"]} == {"null"}


# How many times each screen's requests wait for the database. The server is 7 ms from it, so this,
# not the number of queries, is what a learner waits for: a screen that needs one more trip needs a
# reason. Queries that don't need each other's answers go together (`together!`).
TRIPS = {  # the first is always who is asking
    "/api/me": 2,
    "/api/me/pace?deck_id={deck}": 2,
    "/api/decks": 2,
    "/api/decks/mine": 3,
    "/api/decks/library": 2,
    "/api/decks/{deck}/words": 2,
    "/api/progress": 2,
    "/api/progress/decks": 2,
    "/api/sessions/active": 2,
    "/api/groups": 3,
    "/api/groups/{group}/board": 3,
    "/api/groups/{group}/tests": 2,
    "/api/groups/{group}/tests/{deck}": 2,
    "/api/tasks": 2,
    "/api/readings": 2,
    "/api/reading-assignments": 2,
    "/api/study/pack?device_id=0f8fad5b-d9cb-469f-a165-70867728950e": 2,
    "/api/sync/decks": 4,
    "/api/shadowing/exercises": 2,
    "/api/writing/topics": 1,
}


def test_each_screen_keeps_to_its_trips(client: TestClient) -> None:
    group = class_group(client)
    deck = write_deck(client, group["id"], [SETBACK])
    given = {"group_id": group["id"]}
    client.post(f"/api/decks/{deck['id']}/publish", json=given, headers=as_("olga"))
    learn(client, "pavel", deck)
    made = {}  # path: (status, trips)
    for path in TRIPS:
        response = client.get(path.format(group=group["id"], deck=deck["id"]), headers=as_("pavel"))
        made[path] = (response.status_code, int(response.headers["x-db-trips"]))
    assert made == {path: (200, trips) for path, trips in TRIPS.items()}


# --- the mentor, word for word --------------------------------------------------------------

ASKED: list[tuple[str, dict[str, Any]]] = [
    ("get_stats", {}),
    ("get_practice", {"from": "2026-11-01", "to": "today"}),
    ("get_words", {"state": "struggling"}),
    ("get_words", {"state": "due", "limit": 3}),
    ("get_words", {"state": "learned"}),
    ("get_writing", {"limit": "5"}),
    ("get_reading", {}),
    ("get_calendar", {"date": "2026-11-20"}),
    ("get_progress", {"period": "month"}),
    ("get_progress", {}),
    ("get_week_plan", {}),
    ("what_now", {}),
    ("suggest_activity", {"kind": "vocab", "why": "Пора"}),
    ("propose_goal", {"kind": "ielts", "target": "6.5", "deadline": "2027-06-01"}),
    ("propose_study_times", {"minutes": 25}),
    ("propose_reminders", {"morning": False, "deadline": True}),
    ("recall", {"query": "Канаду и слова"}),
    ("show", {"component": "day"}),
    ("show", {"component": "words"}),
    ("show", {"component": "celebrate"}),
]
EMPTY = dict.fromkeys(("count", "level", "deckId", "articleId"))
PLAN: list[dict[str, Any]] = [
    EMPTY | {"kind": "vocab", "title": "A1–A2", "count": 12, "minutes": 4, "deckId": "a1-a2"},
    EMPTY
    | {
        "kind": "reading",
        "title": "Bees",
        "minutes": 7,
        "level": "B1",
        "articleId": "library:bees",
    },
]


class AsksEverything:
    """A model that calls every tool that only looks, then answers; it keeps what it was told."""

    heard: ClassVar[list[list[Any]]] = []

    def __init__(self, **_: Any) -> None:
        self.chat = SimpleNamespace(completions=SimpleNamespace(create=self.create))

    def create(self, **asked: Any) -> list[Any]:
        self.heard.append(asked["messages"])
        calls = [
            {"index": n, "id": f"c{n}", "function": {"name": name, "arguments": json.dumps(args)}}
            for n, (name, args) in enumerate(ASKED)
        ]
        delta = {"content": "ok"} if len(self.heard) > 1 else {"tool_calls": calls}
        return [SimpleNamespace(choices=[{"delta": delta}])]


def test_a_lessons_answers_cost_a_trip_each_and_little_more(client: TestClient) -> None:
    start, phone, session = device.DAY0, uuid4(), uuid4()
    words = device.fetch_pack(client, "ben", phone, start).json()["decks"][0]["word_ids"][:10]
    ops = [
        device.answer(phone, session, f"c{n}", word, start + timedelta(seconds=n), rate(), new=True)
        for n, word in enumerate(words, start=1)
    ]
    warm = {"ops": ops[:1], "pulled_at": start.isoformat()}
    for sent in (warm, warm | {"ops": ops}):
        answer = client.post("/api/sync/push", json=sent, headers=device.as_("ben", start))
        assert {one["status"] for one in answer.raise_for_status().json()["results"]} == {"applied"}
    # Signing in, the lock, what is known already, the lesson so far; the record and the commit.
    assert int(answer.headers["x-db-trips"]) <= 9 + 6


AUTUMN = """\
WITH picked AS (SELECT word_id, position AS n FROM deck_words
    WHERE deck_id = 'a1-a2' AND position <= 40)
INSERT INTO user_word_progress (user_id, word_id, introduced_at, last_seen_at, due_at,
    lapses, incorrect_count, first_recalled_at)
SELECT :ann, word_id, :now - n * interval '1 day', :now - interval '1 hour',
    :now + (n - 9) * interval '1 day', n % 3, n % 7,
    CASE WHEN n % 4 > 0 THEN :now - n * interval '20 hours' END FROM picked;
INSERT INTO spelling_progress (user_id, word_id, rung, due_at, last_spelled_at)
SELECT :ann, word_id, 1, :now - interval '1 hour', :now - interval '3 days'
FROM deck_words WHERE deck_id = 'a1-a2' AND position <= 6;
INSERT INTO learning_sessions (id, user_id, deck_id, kind, plan, started_at,
    completed_at)
SELECT gen_random_uuid(), :ann, 'a1-a2',
    (ARRAY['study', 'spelling', 'hard'])[1 + n % 3], '[]', :now - n * interval '31 hours',
    :now - n * interval '31 hours' + interval '9 minutes'
FROM generate_series(1, 30) n;
INSERT INTO review_attempts (session_id, user_id, word_id, exercise_id, exercise_type,
    correct, answered_at, rating)
SELECT s.id, :ann, w.word_id, 'x' || w.position,
    CASE WHEN s.kind = 'spelling' THEN 'spelling' ELSE 'card' END,
    CASE WHEN s.kind = 'spelling' THEN w.position % 3 > 0 END,
    s.completed_at, CASE WHEN s.kind <> 'spelling' THEN 1 + w.position % 4 END
FROM learning_sessions s, deck_words w
WHERE s.user_id = :ann AND s.completed_at IS NOT NULL AND w.deck_id = 'a1-a2'
    AND w.position <= 5;
INSERT INTO writing_submissions (id, user_id, client_id, question_id, answer, status,
    time_spent_seconds, evaluation, created_at)
SELECT gen_random_uuid(), :ann, gen_random_uuid(), 'q' || n, 'some words here', 'done',
    600 * n, '{"rubric": "ielts", "band": 6, "summary": "Хорошо", "corrections": [1],
    "criteria": {"grammar": {"band": 6, "next_band": "x"}}}',
    :now - n * interval '4 days'
FROM generate_series(1, 3) n"""


def a_learners_autumn(client: TestClient, db: Session, now: datetime) -> User:
    """Two months of a learner's records, made plainly enough to read."""
    here = {"X-Dev-User": "ann"} | at(now)
    ask = client.put("/api/mentor/coach/goal", json={"kind": "ielts", "target": "7"}, headers=here)
    assert ask.status_code < 300, ask.text
    client.post("/api/sessions", json={"kind": "study", "deck_id": "a1-a2"}, headers=here)
    client.post(
        "/api/mentor/memory/facts", json={"kind": "why", "text": "Хочет в Канаду"}, headers=here
    )
    for title, start, end in (("Школа", 480, 840), ("Сон", 1380, 1440)):
        block = {"title": title, "kind": "other", "weekdays": 127}
        client.post(
            "/api/mentor/schedule",
            json=block | {"start_minute": start, "end_minute": end},
            headers=here,
        )
    early = {"X-Dev-User": "ann"} | at(now - timedelta(days=20))
    client.put(
        "/api/mentor/coach/commitment",
        json={"weekdays": [0, 2, 3, 5], "start_minute": 1140, "minutes": 20},
        headers=early,
    )
    ann = db.scalars(select(User).where(User.auth_subject == "dev|ann")).one()
    for statement in AUTUMN.split(";\n"):
        db.execute(text(statement), {"now": now, "ann": ann.id})
    for n, article in enumerate(list(library_titles_with_level())[:3], start=1):
        db.add(
            ReadingAnswer(
                user_id=ann.id,
                question_ref=f"{article}#1",
                reading_ref=article,
                question_text="?",
                text="an answer",
                words=2,
                sent_at=now - timedelta(days=n, hours=n),
                updated_at=now,
                correct=n % 2 == 0,
            )
        )
    db.commit()
    return ann


def test_the_mentor_is_told_the_same_word_for_word(
    client: TestClient, db: Session, monkeypatch: pytest.MonkeyPatch
) -> None:
    now = datetime(2026, 11, 19, 12, 0, tzinfo=UTC)
    settings = get_settings()
    monkeypatch.setattr(settings, "mentor_testers", "*")
    monkeypatch.setattr(settings, "deepseek_api_key", "test-key")
    ann = a_learners_autumn(client, db, now)
    # First what Python would say, then what Rust did.
    zone = ZoneInfo("Asia/Bishkek")
    system, _, _, _ = mentor._build_context(
        db, ann, "?", settings, now, zone, plan=PLAN, tip_id="streakKeep"
    )
    context = mentor_tools.ToolContext(db=db, user=ann, now=now, zone=zone, plan=PLAN)
    told = [mentor_tools.run(name, context, args).result for name, args in ASKED]
    db.rollback()

    monkeypatch.setattr(openai, "OpenAI", AsksEverything)
    AsksEverything.heard = []
    client.post(
        "/api/mentor/chat/stream",
        json={"message": "?", "new_conversation": True, "plan": PLAN, "tip_id": "streakKeep"},
        headers={"X-Dev-User": "ann"} | at(now, "Asia/Bishkek"),
    ).raise_for_status()
    first, second = AsksEverything.heard
    assert first[0]["content"].splitlines() == system.splitlines()
    results = [json.loads(m["content"]) for m in second if m["role"] == "tool"]
    for (name, args), rust, python in zip(ASKED, results, told, strict=True):
        assert rust == json.loads(json.dumps(python, default=str)), (name, args)


def test_the_mentors_weeks_are_counted_the_same(
    client: TestClient, db: Session, monkeypatch: pytest.MonkeyPatch
) -> None:
    now = datetime(2026, 11, 19, 12, 0, tzinfo=UTC)
    monkeypatch.setattr(get_settings(), "mentor_testers", "*")
    a_learners_autumn(client, db, now)
    for back, name in ((50, "bob"), (16, "eva"), (1, "ann")):
        when = {"X-Dev-User": name} | at(now - timedelta(days=back))
        tap = {"name": "start_tapped", "kind": "vocab", "where": "home"}
        assert client.post("/api/mentor/events", json=tap, headers=when).status_code == 204
    db.execute(
        text(
            "INSERT INTO learning_sessions (id, user_id, deck_id, kind, plan, started_at,"
            " completed_at) SELECT gen_random_uuid(), id, 'a1-a2', 'study', '[]', at, at"
            " FROM users, unnest(ARRAY[:one, :two]::timestamptz[]) at"
            " WHERE auth_subject IN ('dev|bob', 'dev|eva')"
        ),
        {"one": now - timedelta(days=42), "two": now - timedelta(days=16, minutes=-20)},
    )
    db.commit()
    python = [week.as_dict() for week in mentor_metrics.weekly(db, now, weeks=8)]
    db.rollback()
    monkeypatch.setattr(get_settings(), "reminders_token", "s3cret")
    asked = client.get(
        "/api/internal/mentor-metrics?weeks=8",
        headers={"X-Reminders-Token": "s3cret", "X-Dev-Now": now.isoformat()},
    )
    rust = asked.raise_for_status().json()
    assert rust == json.loads(json.dumps(python, default=str))
    assert sum(week["d30"]["eligible"] for week in rust) > 0


def test_a_shadow_answers_and_changes_nothing(client: TestClient, db: Session) -> None:
    """Copies of real requests, on the real database (docs/rust/cutover.md): what a question
    writes on its way, a new device here, is undone; changes are refused."""
    words = client.get("/api/decks/a1-a2/words", headers=as_("pavel")).json()
    kept = "SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM sync_devices)"
    before = tuple(db.execute(text(kept)).one())
    db.commit()
    with rust_server.another(SHADOW="true", AUTH_MODE="dev") as shadow:
        pack = f"/api/study/pack?device_id={uuid4()}"
        for path, who in ((pack, "pavel"), ("/api/me", "never-seen-before")):
            assert shadow.get(path, headers=as_(who)).status_code == 200
        assert shadow.get("/api/decks/a1-a2/words", headers=as_("pavel")).json() == words
        refused = shadow.post("/api/decks", json={"title": "x"}, headers=as_("pavel"))
        assert (refused.status_code, refused.json()["error"]["code"]) == (403, "shadow")
    assert tuple(db.execute(text(kept)).one()) == before
