"""Chivox speech assessment adapter (ADR 0110): the pronunciation part of Speaking and Shadowing.

What Chivox documents (chivox.com/opendoc, "WebSocket" and "English Kernel Doc") and what calling it
on 28 December 2026 showed:

- One WebSocket per check: `connect` (signed), `start` (what to assess), the audio, `stop`; the
  final answer has `eof: 1`, a refusal has `errId`. A second check on the same connection is
  refused ("core is timeout"), so each check opens its own.
- `en.sent.pron` scores a sentence and every word of it, up to 40 s, but not the sounds.
- `en.word.pron` names the sounds of ONE word: what was expected and what was heard. So the
  sentence is scored first, then the weakest words are cut out of the recording and named one by
  one. That is what lets the app say «s instead of θ».
- By itself the sentence score is lenient ("sink" for "think": 91). `gop_adjust` −0.5 told careful
  speech from deliberate mistakes best (87 against 61) in a small test with synthetic voices.
- The account allows only a few checks at once; the server and the worker each keep to their share.

The secret key signs each message and never leaves the server. The app key is part of the address,
so a connection error's own text is never logged or passed on.
"""

from __future__ import annotations

import hashlib
import json
import re
import threading
import time
from collections.abc import Sequence
from contextlib import ExitStack
from dataclasses import dataclass, replace
from typing import TYPE_CHECKING, Any

from app.core.config import Settings
from app.services.speaking import audio as audio_mod
from app.services.speaking.pronunciation import (
    PhonemeScore,
    PronunciationError,
    PronunciationResult,
    WordPronunciationScore,
    free_speech,
)
from app.services.speaking.transcription import TranscriptWord

if TYPE_CHECKING:
    from websockets.sync.client import ClientConnection

SENTENCE = "en.sent.pron"
WORD = "en.word.pron"
STRICTNESS = -0.5
# A word below this may hold a wrong sound ("zis" for "this" got 62), so its sounds are asked for;
# only sounds really heard wrong are ever shown. Careful speech got 78 and more for such words.
WEAK = 75.0
# How many weak words of an answer get their sounds named: each is one more call of 1–3 s.
NAMED_WORDS = 3
_MAX_MS = 38_000  # Chivox's limit is 40 s
_FRAME = 32_768
_CONNECT_S = 5.0
_ANSWER_S = 20.0
# A word cut from the sentence goes with silence around it. With its neighbours' sounds instead, the
# same words came back with every sound "missing" (tried on 28 December 2026).
_WORD_SILENCE_MS = 300
# Weakly said in good English too: cut out alone they'd be blamed for being short.
_WEAK_FORMS = frozenset(
    {"the", "and", "for", "but", "was", "are", "were", "has", "had", "have", "can", "you", "your"}
    | {"his", "her", "him", "our", "from", "that", "than", "them"}
)
_ERRORS = {0: "None", 1: "Insertion", 2: "Omission", 3: "Mispronunciation"}
# "TipId field description": nothing recorded, nothing recognised, no human voice.
_NOT_HEARD_TIPS = frozenset({10000, 10003, 10010})
_NOT_HEARD_ERRORS = frozenset({2, 10000, 10001})
# "Phoneme Comparison Table", the IPA88 column.
_IPA = {
    "ih": "ɪ", "ax": "ə", "oh": "ɒ", "uh": "ʊ", "ah": "ʌ", "eh": "e", "ae": "æ", "iy": "iː",
    "er": "ɜː", "ao": "ɔː", "uw": "uː", "aa": "ɑː", "ey": "eɪ", "ay": "aɪ", "oy": "ɔɪ",
    "aw": "aʊ", "ow": "əʊ", "ia": "ɪə", "ea": "eə", "ua": "ʊə", "sh": "ʃ", "g": "ɡ", "zh": "ʒ",
    "ng": "ŋ", "th": "θ", "ch": "tʃ", "hh": "h", "dh": "ð", "y": "j", "jh": "dʒ",
}  # fmt: skip


@dataclass(frozen=True)
class Account:
    app_key: str
    secret_key: str
    host: str = "cloud.chivox.com"

    def __repr__(self) -> str:
        return f"Account({self.host})"  # the keys stay out of logs and tracebacks


def account(settings: Settings) -> Account | None:
    """None when Chivox is off (no keys): Speaking then uses Azure and Shadowing gives no score."""
    if not settings.chivox_app_key or not settings.chivox_secret_key:
        return None
    return Account(
        settings.chivox_app_key.get_secret_value(),
        settings.chivox_secret_key.get_secret_value(),
        settings.chivox_host,
    )


def reference(text: str) -> str:
    """The sentence as Chivox takes it: its own marks "(s:1)" and "|" can't appear. The length is
    kept, so that a word's place in the answer is its place in our text."""
    text = re.sub("[\u2018\u2019\u02bc]", "'", text)
    return re.sub(r"[^A-Za-z0-9.,!?'\-]", " ", text)


def assess_sentence(
    account: Account, wav: bytes, text: str, *, wait_s: float = 60.0
) -> PronunciationResult:
    """A sentence read or repeated: its score and every word's, without the sounds."""
    if audio_mod.duration_ms(wav) > _MAX_MS:
        wav = audio_mod.slice_wav(wav, 0, _MAX_MS)
    data = _check(
        account,
        SENTENCE,
        wav,
        {"refText": reference(text), "result": {"details": {"gop_adjust": STRICTNESS}}},
        wait_s,
    )
    return _sentence(data, text)


def assess_read_aloud(account: Account, wav: bytes, text: str) -> PronunciationResult:
    return with_sounds(account, wav, assess_sentence(account, wav, text))


def assess_free_speech(
    account: Account, wav: bytes, words: Sequence[TranscriptWord], total_ms: int
) -> PronunciationResult:
    """The learner's own words, piece by piece, as with Azure. How much of the "sentence" was read
    says nothing here (a missing word is a disagreement with Whisper), so accuracy is the score."""

    def piece(clip: bytes, text: str) -> PronunciationResult:
        found = assess_sentence(account, clip, text)
        return replace(
            found,
            pronunciation_score=found.accuracy_score,
            words=[w for w in found.words if w.error_type not in ("Insertion", "Omission")],
        )

    result = free_speech(wav, words, total_ms, piece)
    return with_sounds(account, wav, replace(result, raw={**result.raw, "provider": "chivox"}))


def worth_naming(word: WordPronunciationScore) -> bool:
    """A weak word whose sounds can be named: whole, really said, and not a short weak form."""
    return (
        word.accuracy_score < WEAK
        and word.error_type in ("None", "Mispronunciation")
        and word.start_ms is not None
        and word.end_ms is not None
        and word.word.isalpha()
        and len(word.word) > 2
        and word.word.lower() not in _WEAK_FORMS
    )


def with_sounds(account: Account, wav: bytes, result: PronunciationResult) -> PronunciationResult:
    """The weakest words with their sounds named. One that fails is left without them."""
    weak = sorted(
        (i for i, w in enumerate(result.words) if worth_naming(w)),
        key=lambda i: result.words[i].accuracy_score,
    )[:NAMED_WORDS]
    words = list(result.words)
    for i in weak:
        w = words[i]
        try:
            named = sounds(account, wav, w.word, w.start_ms or 0, w.end_ms or 0)
        except PronunciationError:
            continue
        words[i] = replace(w, phonemes=named)
    return replace(result, words=words)


def sounds(
    account: Account, wav: bytes, word: str, start_ms: int, end_ms: int, *, wait_s: float = 60.0
) -> list[PhonemeScore]:
    """The sounds of one word in the recording: expected, and heard where it differs."""
    clip = audio_mod.with_silence(audio_mod.slice_wav(wav, start_ms, end_ms), _WORD_SILENCE_MS)
    data = _check(account, WORD, clip, {"refText": word}, wait_s)
    details = data["result"].get("details")
    found = details.get("word") if isinstance(details, dict) else None
    phones = found[0].get("phone") if found else None
    spelled = (found[0].get("phoneme") or {}).get("letters") if found else None
    if not isinstance(phones, list):
        raise PronunciationError("bad_response", "Chivox returned no sounds.")
    # An extra sound ("#" expected) is usually a neighbour's, at the edge of the cut.
    said = [p for p in phones if str(p.get("lab", "#")) != "#"]
    letters = str(spelled or "").split("_")
    # Only when they spell this very word, one group to a sound: else none is shown.
    if len(letters) != len(said) or "".join(letters).lower() != word.lower():
        letters = []
    named = []
    for at, phone in enumerate(said):
        heard = str(phone.get("rec") or "#")
        wrong = bool(phone.get("is_err"))
        if heard == "#" and at in (0, len(said) - 1):
            # The cut may have clipped it (the "n" of a well-said "learn"): not the learner's fault.
            wrong = False
        named.append(
            PhonemeScore(
                phoneme=_ipa(str(phone["lab"])),
                # Chivox says right or wrong here, not how much; `heard` tells the screen that.
                accuracy_score=0.0 if wrong else 100.0,
                heard=("" if heard == "#" else _ipa(heard)) if wrong else None,
                letters=letters[at] if letters else None,
            )
        )
    # Most of the word wrong isn't a mistake to teach but a recording it couldn't follow.
    lost = sum(bool(p.get("is_err")) for p in said)
    if 2 * lost > len(said):
        raise PronunciationError("unclear", "Chivox could not make out the word's sounds.")
    return named


def _ipa(sign: str) -> str:
    return _IPA.get(sign, sign)


def _sentence(data: dict[str, Any], text: str) -> PronunciationResult:
    result = data["result"]
    details = result.get("details")
    if not isinstance(details, list) or not isinstance(result.get("overall"), int | float):
        raise PronunciationError("bad_response", "Chivox returned no pronunciation scores.")
    words = []
    for d in details:
        error = _ERRORS.get(d.get("is_err") or 0, "None")
        begin, end = d.get("beginindex", -1), d.get("endindex", -1)
        said = str(d.get("rec") if error == "Insertion" else d.get("lab") or "")
        if said in ("", "#", "UNK"):
            continue
        # As our text writes it («I», not «i»), when the place really is that word's.
        ours = text[begin : end + 1] if begin >= 0 else ""
        placed = reference(ours).lower() == said.lower()
        heard = error != "Omission"
        words.append(
            WordPronunciationScore(
                word=ours if placed else said,
                accuracy_score=float(d.get("score") or 0),
                error_type=error,
                phonemes=[],
                start_ms=int(d["start"]) if heard and "start" in d else None,
                end_ms=int(d["end"]) if heard and "end" in d else None,
                text_start=begin if placed else None,
            )
        )
    scores = {
        "accuracy_score": float(result.get("accuracy") or 0),
        "fluency_score": float((result.get("fluency") or {}).get("overall") or 0),
        "completeness_score": float(result.get("integrity") or 0),
        "pronunciation_score": float(result["overall"]),
    }
    return PronunciationResult(
        **scores,
        words=words,
        raw={
            **scores,
            "provider": "chivox",
            "word_count": len(words),
            "snr": (result.get("info") or {}).get("snr"),
        },
    )


# ── The connection ────────────────────────────────────────────────────────────────

# One check at a time in each process: the server and the worker together make two, the test
# account's limit.
_turn = threading.Lock()


def _check(
    account: Account, core: str, wav: bytes, request: dict[str, Any], wait_s: float
) -> dict[str, Any]:
    """One check, when it is our turn; `busy` when that takes longer than `wait_s`."""
    until = time.monotonic() + wait_s
    if not _turn.acquire(timeout=wait_s):
        raise PronunciationError("busy", "Chivox is busy with other recordings.")
    try:
        while True:
            data = _ask(account, core, wav, request)
            error = str(data.get("error") or "")
            if "concurrency is full" not in error:
                break
            # The other process (or a check that has just ended) holds the place.
            if time.monotonic() + 1 > until:
                raise PronunciationError("busy", "Chivox allows no more checks at once.")
            time.sleep(1)
    finally:
        _turn.release()
    code = data.get("errId")
    if code:
        if code in _NOT_HEARD_ERRORS:
            raise PronunciationError("no_speech", "Chivox heard no speech.")
        if code in (41030, 41031, 41032):
            raise PronunciationError("auth_failed", f"Chivox refused the account ({code}).")
        raise PronunciationError("api_error", f"Chivox error {code}.")
    result = data.get("result")
    if not isinstance(result, dict):
        raise PronunciationError("bad_response", "Chivox returned no result.")
    if (result.get("info") or {}).get("tipId") in _NOT_HEARD_TIPS:
        raise PronunciationError("no_speech", "Chivox heard no speech.")
    return data


def _ask(account: Account, core: str, wav: bytes, request: dict[str, Any]) -> dict[str, Any]:
    from websockets.exceptions import WebSocketException

    audio = {"audioType": "wav", "sampleRate": 16000, "sampleBytes": 2, "channel": 1}
    asked = {
        "coreType": core,
        "rank": 100,
        "attachAudioUrl": 0,  # no link to the recording on their side
        **request,
    }
    try:
        with ExitStack() as stack:
            ws = _connected(stack, account, core)
            ws.send(json.dumps({"cmd": "connect", "param": {"app": _signed(account)}}))
            param = {"app": _signed(account), "audio": audio, "request": asked}
            ws.send(json.dumps({"cmd": "start", "param": param}))
            for at in range(0, len(wav), _FRAME):
                ws.send(wav[at : at + _FRAME])
            ws.send(json.dumps({"cmd": "stop"}))
            until = time.monotonic() + _ANSWER_S
            while True:
                data = json.loads(ws.recv(timeout=max(0.1, until - time.monotonic())))
                if data.get("errId") or data.get("eof") == 1:
                    return dict(data)
    except (OSError, WebSocketException, ValueError) as exc:
        # Its text may hold the address, and so the app key: only its kind goes on.
        kind = type(exc).__name__
        raise PronunciationError("connection_error", f"Chivox connection failed: {kind}") from None


def _connected(stack: ExitStack, account: Account, core: str) -> ClientConnection:
    """Their servers are far away and connecting sometimes hangs: tried twice, briefly."""
    from websockets.sync.client import connect

    address = f"wss://{account.host}/{core}?appkey={account.app_key}"
    try:
        return stack.enter_context(connect(address, open_timeout=_CONNECT_S, close_timeout=1))
    except OSError:  # includes TimeoutError
        return stack.enter_context(connect(address, open_timeout=_CONNECT_S, close_timeout=1))


def _signed(account: Account) -> dict[str, str]:
    """No learner's id or name goes along: `userId` is optional and left out."""
    now = str(int(time.time() * 1000))
    sig = hashlib.sha256((account.app_key + now + account.secret_key).encode()).hexdigest()
    return {"applicationId": account.app_key, "timestamp": now, "alg": "sha256", "sig": sig}
