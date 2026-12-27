"""Copies of real requests for the Rust server: what is copied, what is said about it, and that a
learner never notices."""

import json
import logging
import time
from datetime import timedelta
from typing import Any

import httpx2
import pytest
from fastapi import FastAPI, Response
from fastapi.testclient import TestClient

from app.core.same import differences
from app.core.shadow import Shadow


def test_answers_are_the_same_if_they_say_the_same() -> None:
    one = {"at": "2026-12-25T01:00:00Z", "n": 1, "deck": [{"id": "a", "left": 3}]}
    assert not differences(one, one | {"at": "2026-12-25T06:00:00+05:00", "n": 1.0})
    two = {"at": "2026-12-25T01:00:01Z", "n": True, "deck": [{"id": "a", "left": 4}], "x": 1}
    assert [at for at, _, _ in sorted(differences(one, two))] == [
        ".at",
        ".deck[].left",
        ".n",
        ".x (only in one)",
    ]
    assert not differences(one["at"], two["at"], timedelta(seconds=30))


@pytest.fixture
def copies() -> list[httpx2.Request]:
    return []


def shadowed(copies: list[httpx2.Request], theirs: Any) -> TestClient:
    app = FastAPI()

    @app.get("/api/decks/{deck}")
    def deck(deck: str) -> dict[str, Any]:
        return {"title": "Личное", "left": 3}

    @app.post("/api/decks")
    def make() -> dict[str, str]:
        return {}

    @app.get("/api/health/ready")
    def ready() -> Response:
        return Response(status_code=200)

    def answer(request: httpx2.Request) -> httpx2.Response:
        copies.append(request)
        if isinstance(theirs, Exception):
            raise theirs
        return httpx2.Response(200, json=theirs)

    app.add_middleware(Shadow, url="http://rust", transport=httpx2.MockTransport(answer))
    return TestClient(app)


def said(caplog: pytest.LogCaptureFixture) -> dict[str, Any]:
    """The line about the copy; it is written after the learner has their answer."""
    for _ in range(200):
        lines: list[dict[str, Any]] = [
            vars(r)["fields"] for r in caplog.records if r.getMessage() == "shadow"
        ]
        if lines:
            break
        time.sleep(0.01)
    [line] = lines
    return line


def test_a_question_is_asked_again_with_who_asks_and_only_the_place_of_a_difference_is_logged(
    copies: list[httpx2.Request], caplog: pytest.LogCaptureFixture
) -> None:
    caplog.set_level(logging.INFO)
    with shadowed(copies, {"title": "Другое", "left": 3}) as client:
        headers = {"Authorization": "Bearer t", "Cookie": "c=1"}
        ours = client.get("/api/decks/g-0f8fad5b?x=1", headers=headers)
        assert ours.json() == {"title": "Личное", "left": 3}
        line = said(caplog)
    [copy] = copies
    assert (copy.url.path, copy.url.query) == ("/api/decks/g-0f8fad5b", b"x=1")
    assert copy.headers["authorization"] == "Bearer t" and "cookie" not in copy.headers
    assert (line["path"], line["same"], line["where"]) == (
        "/api/decks/{id}",
        False,
        [".body.title"],
    )
    assert "Личное" not in json.dumps(line, ensure_ascii=False)


def test_changes_and_health_checks_are_never_copied(copies: list[httpx2.Request]) -> None:
    with shadowed(copies, {}) as client:
        client.post("/api/decks")
        client.get("/api/health/ready")
    assert copies == []


def test_a_learner_has_their_answer_whatever_becomes_of_the_copy(
    copies: list[httpx2.Request], caplog: pytest.LogCaptureFixture
) -> None:
    caplog.set_level(logging.INFO)
    with shadowed(copies, httpx2.ConnectError("gone")) as client:
        assert client.get("/api/decks/a1-a2").json()["left"] == 3
        line = said(caplog)
    assert line["status"] == [200, 0] and not line["same"]
