"""What only the Rust server can be asked: how many times a request waits for the database, and
faults the Python tests make by replacing a function (tests/rust_exempt.txt)."""

from datetime import timedelta
from uuid import uuid4

import pytest
from fastapi.testclient import TestClient
from sqlalchemy import text
from sqlalchemy.orm import Session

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
