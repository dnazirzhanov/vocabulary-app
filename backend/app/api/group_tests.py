"""A group's spelling tests (ADR 0046): setting them up, the results, and taking them."""

from typing import Annotated
from uuid import UUID

from fastapi import APIRouter, Path, Query

from app.core.auth import CurrentUser, DbSession
from app.core.clock import Now
from app.schemas.group_tests import (
    AnswerIn,
    MemberResultsOut,
    OpenTestIn,
    SaveAnswerIn,
    SaveTestIn,
    SkipIn,
    StartAttemptIn,
    TestAttemptOut,
    TestDetailOut,
    TestSetupOut,
    TestsOut,
)
from app.services import group_tests

router = APIRouter(tags=["group tests"])

Position = Annotated[int | None, Query(ge=0, le=500)]


@router.get("/groups/{group_id}/tests")
def list_tests(group_id: UUID, user: CurrentUser, db: DbSession, now: Now) -> TestsOut:
    return group_tests.list_tests(db, user, group_id, now)


@router.get("/groups/{group_id}/tests/{deck_id}")
def test_detail(
    group_id: UUID, deck_id: str, user: CurrentUser, db: DbSession, now: Now
) -> TestDetailOut:
    return group_tests.test_detail(db, user, group_id, deck_id, now)


@router.get("/groups/{group_id}/tests/{deck_id}/setup")
def test_setup(group_id: UUID, deck_id: str, user: CurrentUser, db: DbSession) -> TestSetupOut:
    return group_tests.test_setup(db, user, group_id, deck_id)


@router.put("/groups/{group_id}/tests/{deck_id}")
def save_test(
    group_id: UUID, deck_id: str, body: SaveTestIn, user: CurrentUser, db: DbSession
) -> TestSetupOut:
    return group_tests.save_test(db, user, group_id, deck_id, body)


@router.put("/groups/{group_id}/tests/{deck_id}/open")
def set_open(
    group_id: UUID, deck_id: str, body: OpenTestIn, user: CurrentUser, db: DbSession, now: Now
) -> TestDetailOut:
    return group_tests.set_open(db, user, group_id, deck_id, body.open, now)


@router.post("/groups/{group_id}/tests/{deck_id}/attempts")
def start_attempt(
    group_id: UUID, deck_id: str, body: StartAttemptIn, user: CurrentUser, db: DbSession, now: Now
) -> TestAttemptOut:
    """Starts, or returns the attempt already running, so it is safe to repeat."""
    return group_tests.start_attempt(db, user, group_id, deck_id, body.kind, now)


@router.get("/groups/{group_id}/tests/{deck_id}/members/{member_id}")
def member_results(
    group_id: UUID, deck_id: str, member_id: UUID, user: CurrentUser, db: DbSession, now: Now
) -> MemberResultsOut:
    """Every attempt a member finished, with its mistakes: for whoever sets the tests."""
    return group_tests.member_results(db, user, group_id, deck_id, member_id, now)


@router.get("/test-attempts/{attempt_id}")
def get_attempt(
    attempt_id: UUID, user: CurrentUser, db: DbSession, now: Now, at: Position = None
) -> TestAttemptOut:
    """`at`: the word in that place, for going back and forth; without it, the next word to do."""
    return group_tests.get_attempt(db, user, attempt_id, now, at)


@router.put("/test-attempts/{attempt_id}/questions/{question_id}")
def save_answer(
    attempt_id: UUID,
    question_id: Annotated[str, Path(min_length=1, max_length=12)],
    body: SaveAnswerIn,
    user: CurrentUser,
    db: DbSession,
    now: Now,
    at: Position = None,
) -> TestAttemptOut:
    """Saves (or empties) a word's answer until the attempt is handed in, then shows the word at
    `at`. Safe to retry."""
    return group_tests.save_answer(db, user, attempt_id, question_id, body.answer, at, now)


@router.post("/test-attempts/{attempt_id}/submit")
def submit_attempt(attempt_id: UUID, user: CurrentUser, db: DbSession, now: Now) -> TestAttemptOut:
    """Hands the attempt in. Safe to retry."""
    return group_tests.submit_attempt(db, user, attempt_id, now)


@router.post("/test-attempts/{attempt_id}/answers")
def answer_question(
    attempt_id: UUID, body: AnswerIn, user: CurrentUser, db: DbSession, now: Now
) -> TestAttemptOut:
    """Safe to retry: the first answer to a question stands."""
    return group_tests.answer_question(db, user, attempt_id, body.question_id, body.answer, now)


@router.post("/test-attempts/{attempt_id}/skips")
def skip_question(
    attempt_id: UUID, body: SkipIn, user: CurrentUser, db: DbSession, now: Now
) -> TestAttemptOut:
    """Safe to retry: the same skip twice is one skip."""
    return group_tests.skip_question(db, user, attempt_id, body.question_id, body.again, now)
