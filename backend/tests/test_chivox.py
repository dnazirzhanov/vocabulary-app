"""Chivox (ADR 0110): what we send, how we read what comes back, and who takes over when it fails.

A stand-in server speaks its protocol on this computer (connect, start, audio, stop, one answer);
its answers have the shape the real service gave on 28 December 2026. Nothing leaves the machine.
"""

import hashlib
import io
import json
import threading
import time
import uuid
import wave
from collections.abc import Iterator
from datetime import UTC, datetime
from typing import Any
from unittest.mock import patch

import pytest
import websockets.sync.client
from fastapi.testclient import TestClient
from pydantic import SecretStr
from sqlalchemy import select
from websockets.sync.server import ServerConnection, serve

from app.core.config import get_settings
from app.core.db import get_sessionmaker
from app.models.speaking import SpeakingJob
from app.services.speaking import chivox, orchestration
from app.services.speaking.orchestration import _first_that_works
from app.services.speaking.pronunciation import PronunciationError, PronunciationResult
from app.services.speaking.storage import get_storage
from app.services.speaking.transcription import TranscriptResult, TranscriptWord
from tests.speaking_audio import real_webm
from tests.test_shadowing import _seed_exercise, as_
from tests.test_speaking import _enable_speaking, _upload_session

SECRET = "secret-key-never-sent"  # noqa: S105
ACCOUNT = chivox.Account("app-key", SECRET, "chivox.test")
SAID = "I think it's west."


def _word(lab: str, score: float, begin: int, n: int, **more: Any) -> dict[str, Any]:
    end = begin + len(lab) - 1 if begin >= 0 else -1
    times = {"start": n * 300, "end": n * 300 + 280, "beginindex": begin, "endindex": end}
    return {"lab": lab, "rec": lab, "score": score, "is_err": 0, **times, **more}


def _sentence(*words: dict[str, Any], overall: float = 61, tip: int = 0) -> dict[str, Any]:
    result = {
        "overall": overall,
        "accuracy": 72,
        "integrity": 80,
        "fluency": {"overall": 97},
        "info": {"tipId": tip, "snr": 40},
        "details": list(words),
    }
    return {"eof": 1, "result": result}


SENTENCE = _sentence(
    _word("i", 100, 0, 0),
    _word("think", 62, 2, 1),
    _word("#", 0, -1, 2, rec="UNK", is_err=1),
    _word("it's", 90, 8, 3),
    _word("west", 22, 13, 4, is_err=3),
)


def _sounds(*phones: tuple[str, str, int], letters: str = "") -> dict[str, Any]:
    phone = [{"lab": lab, "rec": rec, "is_err": err} for lab, rec, err in phones]
    return {
        "eof": 1,
        "result": {
            "overall": 70,
            "details": {"word": [{"phone": phone, "phoneme": {"letters": letters}}]},
        },
    }


WORDS = {
    "think": _sounds(("#", "ax", 1), ("th", "s", 3), ("ih", "ih", 0), ("ng", "ng", 0)),
    "west": _sounds(
        ("w", "v", 3), ("eh", "eh", 0), ("s", "#", 2), ("t", "t", 0), letters="w_e_s_t"
    ),
}


class FakeChivox:
    def __init__(self) -> None:
        self.asked: list[dict[str, Any]] = []
        self.audio: list[bytes] = []
        self.raw: list[str] = []
        self.sentence: list[dict[str, Any]] = [SENTENCE]
        self.busy = 0  # how many checks to refuse first

    def __call__(self, ws: ServerConnection) -> None:
        audio, start = b"", {}
        for message in ws:
            if isinstance(message, bytes):
                audio += message
                continue
            self.raw.append(message)
            data = json.loads(message)
            if data["cmd"] == "start":
                start = data["param"]
            if data["cmd"] == "stop":
                break
        self.asked.append(start)
        self.audio.append(audio)
        assert ws.request is not None
        assert ws.request.path == f"/{start['request']['coreType']}?appkey=app-key"
        if self.busy:
            self.busy -= 1
            answer = {"errId": 41030, "error": "unauthorized: record concurrency is full"}
        elif start["request"]["coreType"] == "en.word.pron":
            answer = WORDS[start["request"]["refText"]]
        else:
            ws.send(json.dumps({"eof": 0, "result": {"rec": "i"}}))  # an answer in progress
            answer = self.sentence.pop(0) if len(self.sentence) > 1 else self.sentence[0]
        ws.send(json.dumps(answer))

    @property
    def cores(self) -> list[str]:
        return [a["request"]["coreType"] for a in self.asked]


@pytest.fixture
def fake(monkeypatch: pytest.MonkeyPatch) -> Iterator[FakeChivox]:
    handler = FakeChivox()
    real = websockets.sync.client.connect
    with serve(handler, "127.0.0.1", 0) as server:
        port = server.socket.getsockname()[1]
        threading.Thread(target=server.serve_forever, daemon=True).start()

        def local(address: str, **options: Any) -> Any:
            assert address.startswith("wss://chivox.test/")  # never unencrypted, never elsewhere
            path = address.removeprefix("wss://chivox.test")
            return real(f"ws://127.0.0.1:{port}{path}", **options)

        monkeypatch.setattr(websockets.sync.client, "connect", local)
        yield handler
        server.shutdown()


def _wav(ms: int = 3000) -> bytes:
    out = io.BytesIO()
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(16_000)
        w.writeframes(b"\x01\x00" * (16 * ms))
    return out.getvalue()


# ── What is sent ──────────────────────────────────────────────────────────────────


def test_a_check_is_signed_and_carries_the_recording_but_never_the_secret(
    fake: FakeChivox,
) -> None:
    wav = _wav()
    chivox.assess_sentence(ACCOUNT, wav, SAID)
    [start] = fake.asked
    app = start["app"]
    expected = hashlib.sha256(f"app-key{app['timestamp']}{SECRET}".encode()).hexdigest()
    assert app["sig"] == expected and app["alg"] == "sha256"
    assert start["audio"] == {
        "audioType": "wav",
        "sampleRate": 16000,
        "sampleBytes": 2,
        "channel": 1,
    }
    assert start["request"]["attachAudioUrl"] == 0
    assert start["request"]["result"]["details"]["gop_adjust"] == chivox.STRICTNESS
    assert fake.audio == [wav]
    assert SECRET not in "".join(fake.raw) and SECRET not in repr(ACCOUNT)


def test_our_text_cannot_carry_their_marks_and_keeps_its_length() -> None:
    text = "It’s fun(s:1) | «ok» — yes"
    sent = chivox.reference(text)
    assert sent.startswith("It's fun s 1 ") and len(sent) == len(text)
    assert not set(sent) & set("(:|«—")


# ── What comes back ───────────────────────────────────────────────────────────────


def test_a_sentence_gives_its_words_as_our_text_writes_them(fake: FakeChivox) -> None:
    found = chivox.assess_sentence(ACCOUNT, _wav(), SAID)
    assert (found.pronunciation_score, found.completeness_score) == (61, 80)
    assert [(w.word, w.error_type, w.text_start) for w in found.words] == [
        ("I", "None", 0),
        ("think", "None", 2),
        ("it's", "None", 8),
        ("west", "Mispronunciation", 13),
    ]


def test_weak_words_get_their_sounds_weakest_first(fake: FakeChivox) -> None:
    found = chivox.assess_read_aloud(ACCOUNT, _wav(), SAID)
    assert [a["request"]["refText"] for a in fake.asked[1:]] == ["west", "think"]
    west = next(w for w in found.words if w.word == "west")
    assert [(p.phoneme, p.heard) for p in west.phonemes] == [
        ("w", "v"),
        ("e", None),
        ("s", ""),
        ("t", None),
    ]
    think = next(w for w in found.words if w.word == "think")
    # The extra sound at the edge of the cut-out word isn't the learner's mistake.
    assert [(p.phoneme, p.heard) for p in think.phonemes] == [("θ", "s"), ("ɪ", None), ("ŋ", None)]


def test_a_word_is_cut_out_alone_with_silence_around_it(fake: FakeChivox) -> None:
    chivox.sounds(ACCOUNT, _wav(), "west", 1200, 1480)
    with wave.open(io.BytesIO(fake.audio[0]), "rb") as w:
        heard = w.readframes(w.getnframes())
    silence, speech = b"\x00\x00" * 4800, b"\x01\x00" * (16 * 280)
    assert heard == silence + speech + silence


def test_a_word_it_could_not_follow_has_no_sounds_named(fake: FakeChivox) -> None:
    lost = _sounds(("w", "#", 2), ("eh", "#", 2), ("s", "#", 2), ("t", "#", 2))
    with pytest.MonkeyPatch.context() as swap:
        swap.setitem(WORDS, "west", lost)
        found = chivox.assess_read_aloud(ACCOUNT, _wav(), SAID)
    assert next(w for w in found.words if w.word == "west").phonemes == []


def test_a_sound_missing_at_the_words_edge_is_not_blamed_on_the_learner(fake: FakeChivox) -> None:
    """The cut may have clipped it: a well-said "learn" came back without its "n"."""
    with pytest.MonkeyPatch.context() as swap:
        swap.setitem(
            WORDS, "learn", _sounds(("l", "l", 0), ("er", "ao", 3), ("r", "r", 0), ("n", "#", 2))
        )
        named = chivox.sounds(ACCOUNT, _wav(), "learn", 300, 700)
    assert [(p.phoneme, p.heard) for p in named] == [
        ("l", None),
        ("ɜː", "ɔː"),
        ("r", None),
        ("n", None),
    ]


def test_free_speech_is_scored_by_accuracy_not_by_how_much_was_read(fake: FakeChivox) -> None:
    said = [TranscriptWord(w, i * 300, i * 300 + 280, 1) for i, w in enumerate(SAID.split())]
    found = chivox.assess_free_speech(ACCOUNT, _wav(), said, 3000)
    assert found.pronunciation_score == 72
    assert found.raw["provider"] == "chivox"


@pytest.mark.parametrize(
    "answer",
    [{"errId": 10000, "error": "decode"}, _sentence(tip=10010, overall=0)],
    ids=["refused", "tip"],
)
def test_silence_is_no_speech_not_a_low_score(fake: FakeChivox, answer: dict[str, Any]) -> None:
    fake.sentence = [answer]
    with pytest.raises(PronunciationError) as exc:
        chivox.assess_sentence(ACCOUNT, _wav(), SAID)
    assert exc.value.code == "no_speech"


# ── When it is busy or down ───────────────────────────────────────────────────────


def test_a_full_account_is_waited_for_then_given_up(
    fake: FakeChivox, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(time, "sleep", lambda _: None)
    fake.busy = 2
    assert chivox.assess_sentence(ACCOUNT, _wav(), SAID).pronunciation_score == 61
    fake.busy = 1
    with pytest.raises(PronunciationError) as exc:
        chivox.assess_sentence(ACCOUNT, _wav(), SAID, wait_s=0.5)
    assert exc.value.code == "busy"


def test_connecting_is_tried_twice_and_the_failure_never_names_the_key(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    tried = []

    def down(address: str, **_: Any) -> Any:
        tried.append(address)
        raise TimeoutError(address)

    monkeypatch.setattr(websockets.sync.client, "connect", down)
    with pytest.raises(PronunciationError) as exc:
        chivox.assess_sentence(ACCOUNT, _wav(), SAID)
    assert exc.value.code == "connection_error" and len(tried) == 2
    assert "app-key" not in str(exc.value) and exc.value.__suppress_context__


def _result() -> PronunciationResult:
    return PronunciationResult(90, 90, 90, 88, [], {})


def test_azure_takes_over_when_chivox_fails() -> None:
    def fails() -> PronunciationResult:
        raise PronunciationError("busy", "")

    assert _first_that_works(fails, _result).pronunciation_score == 88
    with pytest.raises(PronunciationError) as exc:
        _first_that_works(fails, None)
    assert exc.value.code == "chivox_busy"


def test_chivox_comes_first_and_azure_is_then_not_asked() -> None:
    def never() -> PronunciationResult:
        raise AssertionError("Azure was asked too")

    assert _first_that_works(_result, never).pronunciation_score == 88


def test_an_open_answer_goes_from_the_recording_to_the_feedback_page(
    client: TestClient, fake: FakeChivox, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The worker's whole run on free speech, Chivox on and Azure never asked."""
    _enable_speaking(monkeypatch)
    session_id = str(_upload_session(client, "vera")["id"])
    text = "I think it's west because I like the big old city very much"
    said = text.split()
    words = [TranscriptWord(w, i * 300, i * 300 + 280, 1) for i, w in enumerate(said)]
    transcript = TranscriptResult(text, words, 4000, {})
    now = datetime.now(UTC)
    with get_sessionmaker()() as db:
        job = db.scalar(select(SpeakingJob).where(SpeakingJob.session_id == uuid.UUID(session_id)))
        assert job is not None
        with (
            patch.object(orchestration, "transcribe", return_value=transcript),
            patch.object(orchestration, "assess_free_speech", side_effect=AssertionError),
        ):
            orchestration.run_assess_job(
                db,
                get_storage(get_settings()),
                job,
                openai_api_key=None,
                azure_speech_key="azure-key",
                chivox_account=ACCOUNT,
                now=now,
            )
    session = client.get(f"/api/speaking/sessions/{session_id}", headers=as_("vera")).json()
    found = session["assessment"]
    assert found["pronunciation_score"] == 72
    assert found["evidence"]["azure_pa"]["provider"] == "chivox"
    # Our fluency score stays ours: Chivox's is on another scale.
    assert found["evidence"]["fluency"]["azure_fluency"] is None
    west = next(w for w in found["pronunciation_words"] if w["word"] == "west")
    assert west["phonemes"][0] == {
        "phoneme": "w",
        "accuracy_score": 0.0,
        "heard": "v",
        "letters": "w",
    }
    assert "heard" not in west["phonemes"][1]


# ── Shadowing ─────────────────────────────────────────────────────────────────────


@pytest.fixture
def on(fake: FakeChivox, monkeypatch: pytest.MonkeyPatch) -> FakeChivox:
    monkeypatch.setattr(get_settings(), "chivox_app_key", SecretStr("app-key"))
    monkeypatch.setattr(get_settings(), "chivox_secret_key", SecretStr(SECRET))
    monkeypatch.setattr(get_settings(), "chivox_host", "chivox.test")
    return fake


def _say(client: TestClient, path: str, **fields: Any) -> Any:
    files = {"file": ("recording.webm", real_webm(1.0), "audio/webm")}
    return client.post(
        f"/api/shadowing/exercises/{path}", files=files, data=fields, headers=as_("chi")
    )


def test_a_shadowed_sentence_is_scored_against_the_exercises_own_text(
    client: TestClient, on: FakeChivox
) -> None:
    ex = _seed_exercise("chivox-1")
    on.sentence = [_sentence(_word("hello", 95, 0, 0), _word("world", 40, 6, 1), overall=70)]
    resp = _say(client, f"{ex.id}/sentences/0/score")
    assert resp.status_code == 200, resp.text
    assert on.asked[0]["request"]["refText"] == "Hello world."
    body = resp.json()
    assert body["score"] == 70
    assert [(w["word"], w["score"], w["name_sounds"]) for w in body["words"]] == [
        ("Hello", 95, False),
        ("world", 40, True),
    ]
    assert on.cores == ["en.sent.pron"]  # the sounds are asked for after, so the score is quick


def test_a_words_sounds_only_for_a_word_of_the_sentence(
    client: TestClient, on: FakeChivox, monkeypatch: pytest.MonkeyPatch
) -> None:
    ex = _seed_exercise("chivox-2")
    times = {"start_ms": 300, "end_ms": 580}
    monkeypatch.setitem(WORDS, "world", _sounds(("w", "v", 3), ("er", "er", 0), letters="w_orl_d"))
    resp = _say(client, f"{ex.id}/sentences/0/sounds", word="world", **times)
    assert resp.json()["sounds"] == [
        {"phoneme": "w", "letters": None, "right": False, "heard": "v"},
        {"phoneme": "ɜː", "letters": None, "right": True, "heard": None},
    ]
    refused = _say(client, f"{ex.id}/sentences/0/sounds", word="other", **times)
    assert refused.json()["error"]["code"] == "word_not_found"


def test_silence_failure_and_scoring_off_each_say_so(
    client: TestClient, on: FakeChivox, monkeypatch: pytest.MonkeyPatch
) -> None:
    ex = _seed_exercise("chivox-3")

    def code(path: str = f"{ex.id}/sentences/0/score") -> tuple[int, str]:
        resp = _say(client, path)
        return resp.status_code, resp.json()["error"]["code"]

    on.sentence = [{"errId": 10000, "error": "decode"}]
    assert code() == (422, "no_speech")
    on.sentence = [{"errId": 41030, "error": "unauthorized: invalid expired"}]
    assert code() == (503, "scoring_unavailable")
    assert code(f"{ex.id}/sentences/9/score") == (404, "sentence_not_found")
    monkeypatch.setattr(get_settings(), "chivox_app_key", None)
    assert code() == (503, "scoring_off")


def test_checks_are_limited_per_day(
    client: TestClient, on: FakeChivox, monkeypatch: pytest.MonkeyPatch
) -> None:
    ex = _seed_exercise("chivox-4")
    monkeypatch.setattr(get_settings(), "shadowing_checks_per_day", 1)
    assert _say(client, f"{ex.id}/sentences/0/score").status_code == 200
    assert _say(client, f"{ex.id}/sentences/0/score").status_code == 429
