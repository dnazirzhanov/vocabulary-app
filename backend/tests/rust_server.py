"""The same HTTP tests, asked of the Rust server (docs/rust/conformance.md).

With `RUST_SERVER=<path to the slovar binary>`, every `TestClient` in the suite talks to that
program over a real connection, on the same test database. The tests don't know: settings changed
with `monkeypatch.setattr(get_settings(), …)` are sent to it before the next request, and
`reset_limits()` reaches it too. A route Rust doesn't answer yet is passed on to the Python app
running here, which proves the way over as well; `RUST_ONLY=1` leaves that out, so such a route
fails.

A test that replaces something inside the Python process proves nothing about Rust; those are in
`tests/rust_exempt.txt`, each with where it is proven instead.
"""

import atexit
import base64
import html
import json
import os
import re
import subprocess
import tempfile
import threading
import time
from collections import Counter
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from urllib.parse import parse_qsl

import httpx2
import jwt
import openai
import pytest
import uvicorn
from fastapi import FastAPI
from fastapi.concurrency import run_in_threadpool
from pydantic import SecretStr

from app.api.decks import get_provider
from app.api.push import get_sender
from app.core import ratelimit
from app.core.config import Settings, get_settings
from app.core.errors import ApiError
from app.services import cleanup, mentor, reminders, words
from app.services.generation import _LANGUAGES
from app.services.shadowing import captions, youtube
from app.services.speaking import orchestration
from app.services.speaking.pronunciation import PronunciationError
from app.services.speaking.transcription import TranscriptionError
from app.services.speech import tts
from app.services.writing import evaluator
from app.workers import speaking_worker

BINARY = os.environ.get("RUST_SERVER")
_EVALUATOR = evaluator._ask
_VOICE = tts.synthesize
_OPENAI = openai.OpenAI
_MENTOR = {name: getattr(mentor, name) for name in ("_stream_with_tools", "_call_deepseek")}
_PIPELINE = {
    name: getattr(orchestration, name)
    for name in (
        "transcribe",
        "assess_read_aloud",
        "assess_free_speech",
        "check_grammar_llm",
        "assess_coherence",
        "find_vocabulary_evidence",
        "generate_feedback",
    )
}
# Its own process's business, or the same by construction.
_NOT_SENT = {
    "environment",
    "database_url",
    # Gone: nothing used them (docs/rust/architecture.md).
    "language_tool_url",
    "speaking_worker_id",
}
_TOKEN = "the harness asks"  # noqa: S105 - a test's stand-in secret
_IDS = re.compile(r"/([0-9a-f-]{36}|[a-z]+-[0-9a-f]{12}|a1-a2|b1-b2|c1)(?=/|$)")


class _Current:
    """The Python app of the test under way, for what is passed on, and the services outside that
    Rust asks for: each answered by whatever the test put in its place."""

    app: FastAPI | None = None
    sender: Any = None
    found: captions.Captions
    here = ""

    async def __call__(self, scope: Any, receive: Any, send: Any) -> None:
        if scope["type"] == "lifespan":
            await receive()
            await send({"type": "lifespan.startup.complete"})
            await receive()
            await send({"type": "lifespan.shutdown.complete"})
            return
        services = {
            "deepseek": self._deepseek,
            "jwks": self._jwks,
            "supabase": self._supabase,
            "push": self._push,
            "voice": self._voice,
            "openai": self._openai,
            "azure-stt": self._azure_stt,
            "oembed": self._oembed,
            "yt-dlp": self._yt_dlp,
            "captions": self._captions,
        }
        if service := services.get(scope["path"].split("/")[1]):
            status, answer = await run_in_threadpool(service, scope, await _read(receive))
            headers = [(b"content-type", b"application/json")]
            await send({"type": "http.response.start", "status": status, "headers": headers})
            sent = answer if isinstance(answer, bytes) else json.dumps(answer).encode()
            await send({"type": "http.response.body", "body": sent})
            return
        assert self.app is not None
        await self.app(scope, receive, send)

    def _deepseek(self, _: Any, body: bytes) -> tuple[int, Any]:
        """The model's service: what the test put in its place, asked through the real prompt."""
        asked = json.loads(body)
        messages = asked["messages"]
        system, prompt = (message["content"] for message in messages[:2])
        if asked.get("stream"):
            return 200, _streamed(asked)
        try:
            if "IELTS Writing examiner" in system:
                content = evaluator._ask(system, prompt, get_settings())
            elif system.startswith(("Summarise this chat", "It is now")):
                content = _asked_whole(system, messages[1:])
            else:
                content = _drafted(self.provider(), messages)
        except ApiError as error:
            return 418, {"error": error.code}  # not 5xx: that would be asked again
        return 200, {"choices": [{"finish_reason": "stop", "message": {"content": content}}]}

    def _jwks(self, _: Any, __: bytes) -> tuple[int, Any]:
        return 200, jwt.PyJWKClient("https://unused.example").fetch_data()

    def _supabase(self, scope: Any, _: bytes) -> tuple[int, Any]:
        """Supabase's Admin API, as the test replaced the call to it."""
        assert self.app is not None
        url = self.app.state.settings.auth_issuer + scope["path"].removeprefix("/supabase")
        headers = {name.decode(): value.decode() for name, value in scope["headers"]}
        try:
            return httpx2.delete(url, headers=headers, timeout=5.0).status_code, {}
        except httpx2.HTTPError:
            return 599, {}

    def _push(self, _: Any, body: bytes) -> tuple[int, Any]:
        """The browsers' push services."""
        sent = json.loads(body)
        delivered = self.sender.send(SimpleNamespace(endpoint=sent["endpoint"]), sent["payload"])
        return (201 if delivered else 410), {}

    def _voice(self, _: Any, body: bytes) -> tuple[int, Any]:
        """Azure's text-to-speech."""
        text = html.unescape(re.sub(r"<[^>]+>", "", body.decode()))
        try:
            return 200, tts.synthesize(text, get_settings())
        except ApiError:
            return 500, {}

    def _openai(self, scope: Any, body: bytes) -> tuple[int, Any]:
        """Whisper and the small model of Speaking: each asked is the function that asks it."""
        if scope["path"].endswith("/transcriptions"):
            try:
                heard = _faked("transcribe")(b"", "", "")
            except TranscriptionError as error:
                refused = {"auth_failed": 401, "rate_limited": 429, "audio_rejected": 400}
                return refused.get(error.code, 500), {}
            words = [
                {"word": w.word, "start": w.start_ms / 1000, "end": w.end_ms / 1000}
                for w in heard.words
            ]
            told = {"text": heard.transcript, "duration": heard.duration_ms / 1000}
            return 200, told | {"language": "english", "words": words}
        system = json.loads(body)["messages"][0]["content"]
        asked = {
            "grammar checker": "check_grammar_llm",
            "COHERENCE AND": "assess_coherence",
            "review the VOCABULARY": "find_vocabulary_evidence",
            "encouraging feedback": "generate_feedback",
        }
        name = next(name for words, name in asked.items() if words in system)
        try:
            said = _faked(name)()
        except Exception:
            return 418, {}  # not 5xx: that would be asked again
        return 200, {"choices": [{"message": {"content": json.dumps(said.as_dict())}}]}

    def _azure_stt(self, scope: Any, body: bytes) -> tuple[int, Any]:
        """Azure's pronunciation assessment."""
        sent = dict(scope["headers"])[b"pronunciation-assessment"]
        how = json.loads(base64.b64decode(sent))
        name = "assess_read_aloud" if how["EnableMiscue"] == "True" else "assess_free_speech"
        try:
            found = _faked(name)(body, how["ReferenceText"])
        except PronunciationError as error:
            return {"auth_failed": 401, "rate_limited": 429}.get(error.code, 500), {}
        words = [
            {
                "Word": w.word,
                "AccuracyScore": w.accuracy_score,
                "ErrorType": w.error_type,
                "Phonemes": [
                    {"Phoneme": p.phoneme, "AccuracyScore": p.accuracy_score} for p in w.phonemes
                ],
            }
            for w in found.words
        ]
        best = {
            "AccuracyScore": found.accuracy_score,
            "FluencyScore": found.fluency_score,
            "CompletenessScore": found.completeness_score,
            "PronScore": found.pronunciation_score,
            "Words": words,
        }
        return 200, {"RecognitionStatus": "Success", "NBest": [best]}

    def _oembed(self, scope: Any, _: bytes) -> tuple[int, Any]:
        """YouTube's word on whether its player may show a video."""
        asked = dict(parse_qsl(scope["query_string"].decode()))
        try:
            answer = httpx2.get(youtube.OEMBED, params=asked, timeout=5)
        except httpx2.HTTPError:
            return 503, {}
        return answer.status_code, answer.json() if answer.status_code == 200 else {}

    def _yt_dlp(self, scope: Any, _: bytes) -> tuple[int, Any]:
        """What the yt-dlp program says of a video (see `_program`)."""
        try:
            found = captions.download(scope["query_string"].decode().rsplit("v=", 1)[1])
        except Exception:
            return 500, {}
        if found is None:
            return 200, {}
        self.found = captions.Captions(*found)

        def track(which: str) -> list[dict[str, str]]:
            return [{"ext": "json3", "url": f"{self.here}/captions/{which}"}]

        if self.found.kind == "auto":
            return 200, {"automatic_captions": {"en-orig": track("cues")}}
        words = {"en-orig": track("words")} if self.found.words else {}
        return 200, {"subtitles": {"en": track("cues")}, "automatic_captions": words}

    def _captions(self, scope: Any, _: bytes) -> tuple[int, Any]:
        cues = getattr(self.found, scope["path"].rsplit("/", 1)[1])
        events = [
            {
                "tStartMs": cue["start_ms"],
                "dDurationMs": cue["end_ms"] - cue["start_ms"],
                "segs": [{"utf8": cue["text"]}],
            }
            for cue in cues
        ]
        return 200, {"events": events}

    @property
    def provider(self) -> Any:
        return self.app.dependency_overrides.get(get_provider) if self.app else None


def _asked_whole(system: str, messages: list[Any]) -> str:
    """An answer of the mentor's in one piece, or a chat's summary."""
    if mentor._call_deepseek is _MENTOR["_call_deepseek"]:
        raise ApiError(502, "mentor_failed", "no test put one here")
    return mentor._call_deepseek(system, messages, get_settings())


def _streamed(asked: dict[str, Any]) -> bytes:
    """The mentor's model, answering piece by piece: the function a test put in its place, or its
    fake client, which is given exactly what Rust sent."""
    messages = asked["messages"]
    pieces: list[Any] = []
    if mentor._stream_with_tools is not _MENTOR["_stream_with_tools"]:
        nothing: Any = None
        for event in mentor._stream_with_tools(
            messages[0]["content"], messages[1:], get_settings(), nothing, []
        ):
            pieces.append({"choices": [{"delta": {"content": event["delta"]}}]})
    elif openai.OpenAI is not _OPENAI:
        for chunk in openai.OpenAI().chat.completions.create(**asked):
            pieces.append(_plain(chunk))
    lines = [f"data: {json.dumps(piece)}\n\n" for piece in pieces]
    return "".join([*lines, "data: [DONE]\n\n"]).encode()


def _plain(value: Any) -> Any:
    if isinstance(value, SimpleNamespace):
        return {name: _plain(inner) for name, inner in vars(value).items()}
    return [_plain(inner) for inner in value] if isinstance(value, list) else value


def _faked(name: str) -> Any:
    """What the test put in the pipeline's place of this name; the real one is never asked."""
    found = getattr(orchestration, name)
    if found is _PIPELINE[name]:

        def refused(*_: Any) -> Any:
            if name == "transcribe":
                raise TranscriptionError("auth_failed", "no test put one here")
            raise PronunciationError("auth_failed", "no test put one here")

        return refused
    return found


async def _read(receive: Any) -> bytes:
    body, more = b"", True
    while more:
        message = await receive()
        body, more = body + message["body"], message.get("more_body", False)
    return body


def _part(prompt: str, name: str) -> str:
    return prompt.split(f"<{name}>\n", 1)[1].rsplit(f"\n</{name}>", 1)[0]


def _drafted(provider: Any, messages: list[dict[str, str]]) -> str:
    """What the test's provider says to a prompt: read as the model reads it."""
    system, prompt = (message["content"] for message in messages)
    if "<text>" in prompt and "<words>" in prompt:
        # Choosing among a text's own words (ADR 0105).
        found = re.search(r"Choose the (\d+) .*?CEFR level (\w\d)", system, re.DOTALL)
        assert found, system
        words = _part(prompt, "words").split("\n")
        chosen = provider.choose(_part(prompt, "text"), words, int(found[1]), found[2])
        return json.dumps({"words": chosen})
    scripts = {code: script for code, (_, script, _) in _LANGUAGES.items()}
    language = next(code for code, script in scripts.items() if script in system)

    def listed(name: str) -> list[str]:
        return [line.removeprefix("- ") for line in _part(prompt, name).split("\n")]

    if "<forms>" in prompt:
        questions = 5 if '"questions"' in system else 0
        text = _part(prompt, "text")
        found = provider.gloss(text, listed("forms"), language, questions)
        return str(found.model_dump_json())
    level = prompt.split("level: ", 1)[1][:2]
    if "<words>" in prompt:
        cards = provider.fill(listed("words"), level, language)
    else:
        count = int(re.findall(r"Choose (?:up to )?(\d+)", prompt)[0])
        known = prompt.split("Already in the deck: ", 1)[1].split(".\n", 1)[0]
        avoid = [] if known == "nothing yet" else known.split(", ")
        ask, kind = (
            (provider.topic, "topic") if "<topic>" in prompt else (provider.draft, "material")
        )
        cards = ask(_part(prompt, kind), count, level, avoid, language)
    return json.dumps({"cards": [card.model_dump() for card in cards]})


def _values(settings: Settings) -> dict[str, str]:
    def text(value: object) -> str:
        if isinstance(value, SecretStr):
            return value.get_secret_value()
        return (
            "" if value is None else str(value).lower() if isinstance(value, bool) else str(value)
        )

    return {k: text(v) for k, v in settings if k not in _NOT_SENT}


class RustServer:
    def __init__(self, binary: str) -> None:
        self.current = _Current()
        self.served: Counter[tuple[str, str]] = Counter()
        env = {k: v for k, v in os.environ.items() if k not in {"PORT", "LEGACY_URL"}}
        self.here = self.current.here = self._python()
        env |= {"YOUTUBE_URL": self.here, "YT_DLP": self._program()}
        env["AZURE_TTS_URL"] = f"{self.here}/voice"
        env |= {"OPENAI_URL": f"{self.here}/openai", "AZURE_STT_URL": f"{self.here}/azure-stt"}
        if not os.environ.get("RUST_ONLY"):
            env["LEGACY_URL"] = self.here
        self.first = _values(get_settings())
        self.process = subprocess.Popen(  # noqa: S603
            [binary], env=env | {"PORT": "0"}, stdout=subprocess.PIPE, text=True
        )
        atexit.register(self.process.kill)
        assert self.process.stdout is not None
        line = json.loads(self.process.stdout.readline())
        assert line["message"] == "listening", line
        self.url = f"http://127.0.0.1:{line['port']}"
        self.log: list[str] = []
        threading.Thread(target=self._read_log, daemon=True).start()
        self.sent: dict[str, str] = {}
        self.http = httpx2.Client(base_url=self.url, timeout=60)

    def _python(self) -> str:
        server = uvicorn.Server(uvicorn.Config(self.current, port=0, log_level="error"))
        threading.Thread(target=server.run, daemon=True).start()
        while not server.started:
            time.sleep(0.01)
        return f"http://127.0.0.1:{server.servers[0].sockets[0].getsockname()[1]}"

    def _program(self) -> str:
        """A yt-dlp that asks here instead of YouTube."""
        program = Path(tempfile.mkdtemp(prefix="yt-dlp-")) / "yt-dlp"
        ask = f'for last; do :; done\nexec curl -sf "{self.here}/yt-dlp?$last"\n'
        program.write_text(f"#!/bin/sh\n{ask}")
        program.chmod(0o755)
        return str(program)

    def _read_log(self) -> None:
        assert self.process.stdout is not None
        for line in self.process.stdout:
            entry = json.loads(line)
            if entry.get("level") != "INFO":
                print(line, end="")  # pytest shows it with the failing test
            self.log.append(line)

    def match(self, settings: Settings) -> None:
        """The settings the test has now, there too."""
        now = _values(settings)
        changed = {key: value for key, value in now.items() if value != self.first[key]}
        # Always, so that no test reaches the real one, whatever key it sets.
        changed["deepseek_url"] = f"{self.here}/deepseek"
        if self.current.provider is not None:
            # A test's own drafting provider: reached as the model's service is.
            changed["generation_provider"] = "deepseek"
        if self.current.provider is not None or evaluator._ask is not _EVALUATOR:
            changed["deepseek_api_key"] = "test"
        if tts.synthesize is not _VOICE:
            changed["azure_speech_key"] = "test"
        if settings.auth_mode == "jwt":
            changed["jwks_url"] = f"{self.here}/jwks"
            changed["auth_admin_url"] = f"{self.here}/supabase"
        if sender := self.current.app and self.current.app.dependency_overrides.get(get_sender):
            self.current.sender = sender()
            changed["push_url"] = f"{self.here}/push"
        if changed != self.sent:
            self.http.post("/api/test/settings", json=changed).raise_for_status()
            self.sent = changed

    def reset(self) -> None:
        self.http.post("/api/test/reset").raise_for_status()

    def ask(self, path: str, now: datetime, **settings: str) -> Any:
        """The scheduler's own request, for tests that call the service behind it."""
        changed = self.sent | {"reminders_token": _TOKEN} | settings
        self.http.post("/api/test/settings", json=changed).raise_for_status()
        headers = {"X-Reminders-Token": _TOKEN, "X-Dev-Now": now.isoformat()}
        try:
            return self.http.post(path, headers=headers).raise_for_status().json()
        finally:
            self.http.post("/api/test/settings", json=self.sent).raise_for_status()

    def assess(self, job: Any = None, **keys: str | None) -> bool:
        """The worker's turn: the next answer due, or this job."""
        changed = self.sent | {key: value or "" for key, value in keys.items()}
        self.http.post("/api/test/settings", json=changed).raise_for_status()
        sent = {"job": str(job) if job else None}
        try:
            done = self.http.post("/api/test/speaking/work", json=sent).raise_for_status()
            return bool(done.json())
        finally:
            self.http.post("/api/test/settings", json=self.sent).raise_for_status()

    def saw(self, response: httpx2.Response) -> None:
        by = response.headers.get("x-served-by", "?")
        route = _IDS.sub("/…", response.request.url.path)
        self.served[(by, f"{response.request.method} {route}")] += 1


server = RustServer(BINARY) if BINARY else None


@contextmanager
def another(**settings: str) -> Iterator[httpx2.Client]:
    """A server of its own, for what is decided when it starts."""
    env = os.environ | settings | {"PORT": "0"}
    with subprocess.Popen([str(BINARY)], env=env, stdout=subprocess.PIPE, text=True) as process:  # noqa: S603
        try:
            assert process.stdout is not None
            port = json.loads(process.stdout.readline())["port"]
            yield httpx2.Client(base_url=f"http://localhost:{port}")
        finally:
            process.terminate()


def release(**env_: str) -> list[Any]:
    """What a deploy runs before the new version starts; what it logged."""
    with tempfile.TemporaryDirectory() as folder:
        env = os.environ | {"SPEAKING_AUDIO_DIR": folder, "SPEAKING_STORAGE_MODE": "filesystem"}
        env |= env_
        done = subprocess.run(  # noqa: S603
            [str(BINARY), "release"], env=env, capture_output=True, text=True, check=False
        )
    assert done.returncode == 0, done.stdout
    return [json.loads(line) for line in done.stdout.splitlines()]


def client_for(running: RustServer) -> Callable[..., httpx2.Client]:
    """What stands in for Starlette's `TestClient`."""

    class RustClient(httpx2.Client):
        __test__ = False  # pytest takes a `Test…` name for a test

        def __init__(self, app: FastAPI, headers: dict[str, str] | None = None, **_: Any) -> None:
            self.app = app
            running.current.app = app
            sent = {"user-agent": "testclient"} | (headers or {})
            super().__init__(base_url=running.url, headers=sent, follow_redirects=True, timeout=60)

        def send(self, request: httpx2.Request, **kwargs: Any) -> httpx2.Response:
            running.current.app = self.app
            running.match(getattr(self.app.state, "settings", None) or get_settings())
            response = super().send(request, **kwargs)
            running.saw(response)
            return response

    return RustClient


def install() -> None:
    """Before any test module is imported."""
    if server is None:
        return
    running = server
    import fastapi.testclient

    import app.main

    make = app.main.create_app

    def create_app(settings: Settings | None = None) -> FastAPI:
        made = make(settings)
        made.state.settings = settings
        return made

    reset = ratelimit.reset_limits

    def reset_both() -> None:
        reset()
        running.reset()

    def clean_up(_: Any, now: datetime) -> cleanup.Cleaned:
        return cleanup.Cleaned(**running.ask("/api/internal/cleanup", now))

    def send_reminders(_: Any, now: datetime, sender: Any, max_seconds: float = 50) -> Any:
        running.current.sender = sender
        settings = {
            "push_url": f"{running.here}/push",
            "scheduled_work_seconds": str(max(0, int(max_seconds))),
        }
        return reminders.Sent(**running.ask("/api/internal/reminders", now, **settings))

    forget = words.forget_glossary

    def forget_both() -> None:
        forget()
        running.reset()

    def run_assess_job(
        db: Any,
        _: Any,
        job: Any,
        *,
        openai_api_key: str | None,
        azure_speech_key: str | None = None,
        **__: Any,
    ) -> None:
        job_id = job.id
        db.commit()
        running.assess(job_id, openai_api_key=openai_api_key, azure_speech_key=azure_speech_key)

    def process_one(
        _: Any, __: Any, ___: str, openai_api_key: str, azure_speech_key: str | None, *____: Any
    ) -> bool:
        return running.assess(openai_api_key=openai_api_key, azure_speech_key=azure_speech_key)

    def recover(_: Any) -> int:
        return int(running.http.post("/api/test/speaking/recover").raise_for_status().json())

    orchestration.run_assess_job = run_assess_job  # type: ignore[assignment]
    speaking_worker._process_one = process_one  # type: ignore[assignment]
    speaking_worker.recover = recover  # type: ignore[assignment]
    cleanup.clean_up = clean_up  # type: ignore[assignment]
    reminders.send_reminders = send_reminders  # type: ignore[assignment]
    words.forget_glossary = forget_both
    app.main.create_app = create_app
    ratelimit.reset_limits = reset_both
    fastapi.testclient.TestClient = client_for(running)  # type: ignore[assignment, misc]


def exempt() -> dict[str, str]:
    """Tests about the inside of the Python app, and where each is proven for Rust instead."""
    lines = (Path(__file__).parent / "rust_exempt.txt").read_text().splitlines()
    named = (line.split("  ", 1) for line in lines if line and not line.startswith("#"))
    return {test: where.strip() for test, where in named}


def choose(items: list[pytest.Item]) -> None:
    known = exempt() if server else {}
    for item in items:
        name = item.nodeid.removeprefix("tests/").split("[")[0]
        only_rust = item.get_closest_marker("rust_server") is not None
        if only_rust and server is None:
            item.add_marker(pytest.mark.skip(reason="asks the Rust server (RUST_SERVER)"))
        elif where := known.get(name) or known.get(name.split("::")[0]):
            item.add_marker(pytest.mark.skip(reason=f"for Rust: {where}"))


def summary() -> list[str]:
    if server is None:
        return []
    passed_on = sorted(route for (by, route) in server.served if by != "rust")
    here = sum(1 for (by, _) in server.served if by == "rust")
    return [f"Rust answered {here} routes; passed on to Python: {len(passed_on)}", *passed_on]
