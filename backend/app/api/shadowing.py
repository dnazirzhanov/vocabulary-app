"""Shadowing feature HTTP endpoints."""

import re
import uuid
from typing import Annotated

from fastapi import APIRouter, Depends, File, Form, Header, UploadFile
from fastapi.responses import Response

from app.core.auth import CurrentUser, DbSession
from app.core.clock import Now
from app.core.config import Settings, get_settings
from app.core.errors import ApiError
from app.core.logging import logger
from app.core.ratelimit import limit_shadowing_checks, limit_youtube_captions
from app.models import ShadowingExercise, User
from app.schemas.shadowing import (
    AttemptListItem,
    AttemptOut,
    CreateAttemptIn,
    ExerciseIn,
    ExerciseOut,
    ExercisePatch,
    ExerciseStatusOut,
    ScoredWordOut,
    SentenceOut,
    SentenceScoreOut,
    SoundOut,
    WordSoundsOut,
    YouTubeCheckIn,
    YouTubeTranscriptIn,
    YouTubeTranscriptOut,
    YouTubeVideoOut,
)
from app.services.shadowing import attempts as attempts_svc
from app.services.shadowing import captions as captions_svc
from app.services.shadowing import exercises as exercises_svc
from app.services.shadowing import youtube as youtube_svc
from app.services.speaking import chivox
from app.services.speaking.audio import AudioConversionError, to_wav_16k_mono
from app.services.speaking.pronunciation import PronunciationError
from app.services.speaking.storage import get_storage

router = APIRouter(tags=["shadowing"])

DepSettings = Annotated[Settings, Depends(get_settings)]


def _exercise_out(ex: ShadowingExercise, user: User) -> ExerciseOut:
    return ExerciseOut(
        source="youtube" if ex.source == "youtube" else "file",
        youtube_id=ex.youtube_id,
        clip_start_ms=ex.clip_start_ms,
        clip_end_ms=ex.clip_end_ms,
        thumbnail_url=ex.thumbnail_url,
        mine=ex.created_by == user.id,
        id=ex.id,
        slug=ex.slug,
        title=ex.title,
        description=ex.description,
        difficulty=ex.difficulty,
        language=ex.language,
        duration_ms=ex.duration_ms,
        transcript=ex.transcript,
        sentences=[SentenceOut(**s) for s in (ex.sentences or [])],
        speaker=ex.speaker,
        has_audio=bool(ex.audio_path),
        display_order=ex.display_order,
    )


@router.get("/shadowing/exercises")
def list_exercises(db: DbSession, user: CurrentUser) -> list[ExerciseOut]:
    """Curated ones, my own and those my groups' tasks link (ADR 0097)."""
    return [_exercise_out(ex, user) for ex in youtube_svc.visible(db, user)]


@router.post("/shadowing/youtube/check")
def check_youtube(body: YouTubeCheckIn, user: CurrentUser) -> YouTubeVideoOut:
    """Whether YouTube's player may show this video here, with its title."""
    return youtube_svc.check(body.url)


@router.post("/shadowing/youtube/transcript", dependencies=[Depends(limit_youtube_captions)])
def youtube_transcript(
    body: YouTubeTranscriptIn,
    db: DbSession,
    user: CurrentUser,
    now: Now,
    settings: DepSettings,
) -> YouTubeTranscriptOut:
    """The video's own captions, fetched once for everyone (ADR 0100); 404 means paste them."""
    found = captions_svc.transcript(db, body.youtube_id, now, settings.youtube_captions)
    kind = "manual" if found.kind == "manual" else "auto"
    words = found.words if kind == "manual" else None
    return YouTubeTranscriptOut(kind=kind, cues=found.cues, words=words)


@router.post("/shadowing/exercises", status_code=201)
def create_exercise(body: ExerciseIn, db: DbSession, user: CurrentUser, now: Now) -> ExerciseOut:
    return _exercise_out(youtube_svc.create(db, user, body, now), user)


@router.patch("/shadowing/exercises/{exercise_id}")
def update_exercise(
    exercise_id: uuid.UUID, body: ExercisePatch, db: DbSession, user: CurrentUser
) -> ExerciseOut:
    return _exercise_out(youtube_svc.update(db, user, exercise_id, body), user)


@router.delete("/shadowing/exercises/{exercise_id}", status_code=204)
def delete_exercise(exercise_id: uuid.UUID, db: DbSession, user: CurrentUser) -> Response:
    youtube_svc.remove(db, user, exercise_id)
    return Response(status_code=204)


@router.get("/shadowing/exercises/{exercise_id}/audio")
def get_exercise_audio(
    exercise_id: uuid.UUID,
    db: DbSession,
    settings: DepSettings,
    range_header: Annotated[str | None, Header(alias="Range")] = None,
) -> Response:
    ex = exercises_svc.by_id(db, exercise_id)
    if ex is None or not ex.is_active:
        raise ApiError(404, "exercise_not_found", "Exercise not found")
    if not ex.audio_path:
        raise ApiError(404, "audio_not_available", "Audio not available for this exercise")

    storage = get_storage(settings)
    if storage.mode == "supabase":
        # Return signed URL redirect
        import httpx2 as httpx

        base = settings.supabase_url
        key = settings.supabase_secret_key
        if not base or key is None:
            raise ApiError(503, "storage_misconfigured", "Supabase not configured")
        url = f"{base}/storage/v1/object/sign/{settings.speaking_audio_bucket}/{ex.audio_path}"
        resp = httpx.post(
            url,
            json={"expiresIn": 3600},
            headers={"Authorization": f"Bearer {key.get_secret_value()}"},
            timeout=10.0,
        )
        if resp.status_code >= 400:
            raise ApiError(502, "storage_error", "Could not generate audio URL")
        signed = resp.json().get("signedURL", "")
        # Supabase returns a relative path (e.g. /object/sign/…); make it absolute.
        if signed.startswith("/"):
            signed = f"{base}/storage/v1{signed}"
        return Response(status_code=302, headers={"Location": signed})

    # FileSystem (development, tests): served here, with byte ranges so the player can seek.
    data = storage.download_sync(ex.audio_path)
    return audio_response(
        data,
        ex.audio_mime_type or "audio/mpeg",
        range_header,
        cache="public, max-age=3600",
    )


# ── How a sentence was said (ADR 0110) ────────────────────────────────────────────

# A learner waits at the screen: past this the sentence simply goes without a score.
_SCORE_WAIT_S = 8.0


def _said(
    db: DbSession,
    user: CurrentUser,
    settings: Settings,
    exercise_id: uuid.UUID,
    index: int,
    file: UploadFile,
) -> tuple[chivox.Account, str, bytes]:
    """Who assesses, the exercise's own sentence and the recording as WAV; nothing is kept."""
    account = chivox.account(settings)
    if account is None:
        raise ApiError(503, "scoring_off", "Pronunciation scoring is not set up")
    ex = exercises_svc.by_id(db, exercise_id)
    if ex is None or not ex.is_active or not youtube_svc.may_open(db, user, ex):
        raise ApiError(404, "exercise_not_found", "Exercise not found")
    sentences = ex.sentences or []
    if not 0 <= index < len(sentences):
        raise ApiError(404, "sentence_not_found", "Sentence not found")
    text = str(sentences[index]["text"])
    # The assessment takes seconds: the database connection goes back meanwhile.
    db.close()
    content = file.file.read(settings.speaking_max_audio_bytes + 1)
    if len(content) > settings.speaking_max_audio_bytes:
        raise ApiError(413, "audio_too_large", "Recording exceeds maximum allowed size")
    try:
        return account, text, to_wav_16k_mono(content, timeout_s=15)
    except AudioConversionError as exc:
        raise ApiError(422, "audio_unreadable", "Could not read the recording") from exc


def _scoring_error(exc: PronunciationError) -> ApiError:
    if exc.code == "no_speech":
        return ApiError(422, "no_speech", "No speech was heard")
    logger.warning("Shadowing score failed: %s", exc.code)
    return ApiError(503, "scoring_unavailable", "Pronunciation scoring is unavailable now")


@router.post(
    "/shadowing/exercises/{exercise_id}/sentences/{index}/score",
    dependencies=[Depends(limit_shadowing_checks)],
)
def score_sentence(
    exercise_id: uuid.UUID,
    index: int,
    db: DbSession,
    user: CurrentUser,
    settings: DepSettings,
    file: Annotated[UploadFile, File()],
) -> SentenceScoreOut:
    account, text, wav = _said(db, user, settings, exercise_id, index, file)
    try:
        found = chivox.assess_sentence(account, wav, text, wait_s=_SCORE_WAIT_S)
    except PronunciationError as exc:
        raise _scoring_error(exc) from exc
    return SentenceScoreOut(
        score=round(found.pronunciation_score),
        words=[
            ScoredWordOut(
                word=w.word,
                score=round(w.accuracy_score),
                error=None if w.error_type == "None" else w.error_type,
                text_start=w.text_start,
                start_ms=w.start_ms,
                end_ms=w.end_ms,
                name_sounds=chivox.worth_naming(w),
            )
            for w in found.words
        ],
    )


@router.post(
    "/shadowing/exercises/{exercise_id}/sentences/{index}/sounds",
    dependencies=[Depends(limit_shadowing_checks)],
)
def word_sounds(
    exercise_id: uuid.UUID,
    index: int,
    db: DbSession,
    user: CurrentUser,
    settings: DepSettings,
    file: Annotated[UploadFile, File()],
    word: Annotated[str, Form(min_length=2, max_length=40)],
    start_ms: Annotated[int, Form(ge=0, le=60_000)],
    end_ms: Annotated[int, Form(ge=0, le=60_000)],
) -> WordSoundsOut:
    """The sounds of one word of the recording just scored, each right or what was heard."""
    account, text, wav = _said(db, user, settings, exercise_id, index, file)
    if word.lower() not in re.findall(r"[a-z]+", text.lower()) or end_ms <= start_ms:
        raise ApiError(422, "word_not_found", "That word is not in the sentence")
    try:
        named = chivox.sounds(account, wav, word, start_ms, end_ms, wait_s=_SCORE_WAIT_S)
    except PronunciationError as exc:
        raise _scoring_error(exc) from exc
    return WordSoundsOut(
        sounds=[
            SoundOut(phoneme=p.phoneme, letters=p.letters, right=p.heard is None, heard=p.heard)
            for p in named
        ]
    )


@router.post("/shadowing/attempts")
def create_attempt(
    body: CreateAttemptIn,
    db: DbSession,
    user: CurrentUser,
) -> AttemptOut:
    ex = exercises_svc.by_id(db, body.exercise_id)
    if ex is None or not ex.is_active or not youtube_svc.may_open(db, user, ex):
        raise ApiError(404, "exercise_not_found", "Exercise not found")
    attempt = attempts_svc.create(db, user, body.exercise_id)
    return AttemptOut(
        id=attempt.id,
        exercise_id=attempt.exercise_id,
        duration_ms=attempt.duration_ms,
        completed_at=attempt.completed_at,
        created_at=attempt.created_at,
    )


@router.post("/shadowing/attempts/{attempt_id}/audio")
async def upload_attempt_audio(
    attempt_id: uuid.UUID,
    db: DbSession,
    user: CurrentUser,
    settings: DepSettings,
    file: UploadFile = File(...),  # noqa: B008
    duration_ms: int | None = Form(None),
) -> AttemptOut:
    attempt = attempts_svc.get_own(db, attempt_id, user.id)
    if attempt is None:
        raise ApiError(404, "attempt_not_found", "Attempt not found")
    content = await file.read()
    if len(content) > settings.speaking_max_audio_bytes:
        raise ApiError(413, "audio_too_large", "Recording exceeds maximum allowed size")
    mime = file.content_type or "audio/webm"
    storage = get_storage(settings)
    await attempts_svc.upload_audio(db, storage, attempt, content, mime, duration_ms)
    return AttemptOut(
        id=attempt.id,
        exercise_id=attempt.exercise_id,
        duration_ms=attempt.duration_ms,
        completed_at=attempt.completed_at,
        created_at=attempt.created_at,
    )


@router.get("/shadowing/attempts/{attempt_id}/audio")
def get_attempt_audio(
    attempt_id: uuid.UUID,
    db: DbSession,
    user: CurrentUser,
    settings: DepSettings,
    range_header: Annotated[str | None, Header(alias="Range")] = None,
) -> Response:
    attempt = attempts_svc.get_own(db, attempt_id, user.id)
    if attempt is None:
        raise ApiError(404, "attempt_not_found", "Attempt not found")
    if not attempt.audio_path:
        raise ApiError(404, "audio_not_available", "Audio not uploaded yet")

    storage = get_storage(settings)
    data = storage.download_sync(attempt.audio_path)
    return audio_response(
        data, attempt.audio_mime_type or "audio/webm", range_header, cache="private"
    )


_RANGE = re.compile(r"bytes=(\d*)-(\d*)")


def audio_response(
    data: bytes, media_type: str, range_header: str | None, *, cache: str
) -> Response:
    """The audio with its length, or the byte range asked for (206).

    Browsers seek in audio with Range requests; a reply without a length or ranges leaves the
    player unable to seek and showing no duration."""
    size = len(data)
    headers = {"Accept-Ranges": "bytes", "Cache-Control": cache}
    match = _RANGE.fullmatch((range_header or "").strip())
    if not match or not size:
        return Response(content=data, media_type=media_type, headers=headers)
    first, last = match.groups()
    if first:
        start, end = int(first), min(int(last), size - 1) if last else size - 1
    elif last:  # "bytes=-500": the last 500 bytes
        start, end = max(0, size - int(last)), size - 1
    else:
        return Response(content=data, media_type=media_type, headers=headers)
    if start >= size or start > end:
        return Response(status_code=416, headers={**headers, "Content-Range": f"bytes */{size}"})
    return Response(
        content=data[start : end + 1],
        status_code=206,
        media_type=media_type,
        headers={**headers, "Content-Range": f"bytes {start}-{end}/{size}"},
    )


@router.post("/shadowing/attempts/{attempt_id}/complete")
def complete_attempt(
    attempt_id: uuid.UUID,
    db: DbSession,
    user: CurrentUser,
) -> AttemptOut:
    attempt = attempts_svc.get_own(db, attempt_id, user.id)
    if attempt is None:
        raise ApiError(404, "attempt_not_found", "Attempt not found")
    attempt = attempts_svc.complete(db, attempt)
    return AttemptOut(
        id=attempt.id,
        exercise_id=attempt.exercise_id,
        duration_ms=attempt.duration_ms,
        completed_at=attempt.completed_at,
        created_at=attempt.created_at,
    )


@router.get("/shadowing/exercises/{exercise_id}/attempts")
def get_exercise_attempts(
    exercise_id: uuid.UUID,
    db: DbSession,
    user: CurrentUser,
) -> ExerciseStatusOut:
    ex = exercises_svc.by_id(db, exercise_id)
    if ex is None or not ex.is_active:
        raise ApiError(404, "exercise_not_found", "Exercise not found")
    all_attempts = attempts_svc.list_for_user(db, user.id, exercise_id)
    return ExerciseStatusOut(
        exercise_id=exercise_id,
        attempts_count=len(all_attempts),
        completed_count=sum(1 for a in all_attempts if a.completed_at is not None),
        last_attempted_at=all_attempts[0].created_at if all_attempts else None,
    )


@router.get("/shadowing/exercises/{exercise_id}/my-attempts")
def list_my_attempts(
    exercise_id: uuid.UUID,
    db: DbSession,
    user: CurrentUser,
) -> list[AttemptListItem]:
    ex = exercises_svc.by_id(db, exercise_id)
    if ex is None or not ex.is_active:
        raise ApiError(404, "exercise_not_found", "Exercise not found")
    all_attempts = attempts_svc.list_for_user(db, user.id, exercise_id)
    return [
        AttemptListItem(
            id=a.id,
            duration_ms=a.duration_ms,
            completed_at=a.completed_at,
            created_at=a.created_at,
            has_audio=bool(a.audio_path),
        )
        for a in all_attempts
    ]
