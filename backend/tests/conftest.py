import os
from collections.abc import Iterator
from datetime import datetime
from pathlib import Path
from typing import Any

import pytest

# Tests always run against the dedicated test database, never the dev one.
os.environ["ENVIRONMENT"] = "test"
os.environ["DATABASE_URL"] = os.environ.get(
    "TEST_DATABASE_URL", "postgresql+psycopg://localhost/vocab_test"
)
# Never a real model call from tests, whatever .env holds (ADR 0018). The mentor reads the key
# itself, so it is blanked too; a test that needs one sets it with monkeypatch.
os.environ["GENERATION_PROVIDER"] = "demo"
os.environ["DEEPSEEK_API_KEY"] = ""
os.environ["CHIVOX_APP_KEY"] = os.environ["CHIVOX_SECRET_KEY"] = ""  # ADR 0110: the same
# The ready-made course is hidden in production (ADR 0093); the suite still proves it works.
os.environ["COURSE_DECKS"] = "true"

from tests import rust_server

rust_server.install()  # with RUST_SERVER set, the same tests are asked of the Rust server

from alembic import command
from alembic.config import Config
from fastapi.testclient import TestClient
from sqlalchemy import text
from sqlalchemy.orm import Session

from app.core.db import get_engine, get_sessionmaker
from app.core.ratelimit import reset_limits
from app.main import create_app
from app.services.content import (
    DeckContent,
    import_deck,
    import_glossary,
    parse_deck,
    parse_glossary,
)
from tests.support import Play, Ratings, Spellings, at, finish, spell_today

BACKEND = Path(__file__).resolve().parents[1]
CONTENT = BACKEND.parent / "content"
LEVELS = ("a1-a2", "b1-b2", "c1")
# Supabase's Data API roles, granted everything new in `public` as a new Supabase project does, so
# the migrations are proven to shut them out (ADR 0058; tests/test_no_public_access.py).
SUPABASE_API_ROLES = """
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
    CREATE ROLE anon NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
    CREATE ROLE authenticated NOLOGIN;
  END IF;
END $$;
ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT ALL ON TABLES TO anon, authenticated;
ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT ALL ON SEQUENCES TO anon, authenticated;
"""


def pytest_collection_modifyitems(items: list[pytest.Item]) -> None:
    rust_server.choose(items)


def pytest_terminal_summary(terminalreporter: pytest.TerminalReporter) -> None:
    for line in rust_server.summary():
        terminalreporter.write_line(line)


@pytest.fixture(scope="session")
def starter_content() -> DeckContent:
    """The first level (A1–A2): the deck most tests study."""
    return parse_deck(CONTENT / "a1-a2")


@pytest.fixture(scope="session")
def database(starter_content: DeckContent) -> None:
    """Fresh schema once per run. Downgrading first also proves every migration reverses. The Rust
    server makes its own, as a release does: the suite then proves its migrations and content."""
    if rust_server.server is not None:
        with get_engine().begin() as connection:
            connection.execute(text("DROP SCHEMA public CASCADE"))
            connection.execute(text("CREATE SCHEMA public"))
            connection.execute(text("GRANT USAGE ON SCHEMA public TO PUBLIC"))
            connection.execute(text(SUPABASE_API_ROLES))
        rust_server.release()
        return
    config = Config(str(BACKEND / "alembic.ini"))
    with get_engine().begin() as connection:
        connection.execute(text(SUPABASE_API_ROLES))
    command.downgrade(config, "base")
    command.upgrade(config, "head")
    with get_sessionmaker()() as db:
        for level in LEVELS:
            import_deck(db, parse_deck(CONTENT / level))
        import_glossary(db, parse_glossary(CONTENT / "glossary.yaml"))


@pytest.fixture
def db(database: None) -> Iterator[Session]:
    # Learner data and teachers' decks are wiped before each test; the course stays loaded. Users
    # go by DELETE: a TRUNCATE would cascade to every deck, since decks name their author.
    with get_engine().begin() as connection:
        connection.execute(
            text(
                "TRUNCATE learning_sessions, review_attempts, user_word_progress,"
                " spelling_progress, pace_dismissals, deck_paces, push_subscriptions, groups,"
                " group_members, deck_assignments, deleted_logins, study_day_totals,"
                " speaking_assessments, speaking_jobs, speaking_audio_assets, speaking_sessions,"
                " pronunciation_audio, learner_facts, mentor_timeline, mentor_events,"
                " shadowing_attempts, shadowing_exercises, youtube_transcripts"
                " CASCADE"
            )
        )
        connection.execute(text("DELETE FROM decks WHERE kind = 'user'"))
        connection.execute(text("DELETE FROM users"))
    with get_sessionmaker()() as session:
        yield session


@pytest.fixture
def client(db: Session) -> Iterator[TestClient]:
    reset_limits()
    with TestClient(create_app()) as test_client:
        yield test_client


@pytest.fixture
def play(client: TestClient) -> Play:
    """Runs a whole session at a moment (tests.support.finish), cards rated as in `ratings`
    (default «Хорошо»); after a study session, today's spelling too (as a learner keeps the
    day's plan), built right unless `spellings` says otherwise, unless `spell=False`."""

    def run(
        start: dict[str, str],
        moment: datetime,
        ratings: Ratings | None = None,
        time_zone: str = "UTC",
        spellings: Spellings | None = None,
        spell: bool = True,
    ) -> dict[str, Any]:
        # Each played lesson stands for minutes of real answering: a fresh rate-limit window.
        reset_limits()
        headers = at(moment, time_zone)
        session = client.post("/api/sessions", json=start, headers=headers).json()
        finish(client, session, headers, ratings)
        summary: dict[str, Any] = client.post(
            f"/api/sessions/{session['id']}/complete", headers=headers
        ).json()
        if spell and start.get("kind") == "study":
            spell_today(client, headers, start["deck_id"], spellings)
        return summary

    return run
