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
import json
import os
import re
import subprocess
import threading
import time
from collections import Counter
from collections.abc import Callable
from pathlib import Path
from typing import Any

import httpx2
import uvicorn
from fastapi import FastAPI

from app.core import ratelimit
from app.core.config import Settings, get_settings

BINARY = os.environ.get("RUST_SERVER")
# Its own process's business, or the same by construction.
_NOT_SENT = {"environment", "database_url", "web_dist"}
_IDS = re.compile(r"/([0-9a-f-]{36}|[a-z]+-[0-9a-f]{12}|a1-a2|b1-b2|c1)(?=/|$)")


class _Current:
    """The Python app of the test under way, for what is passed on."""

    app: FastAPI | None = None

    async def __call__(self, scope: Any, receive: Any, send: Any) -> None:
        if scope["type"] == "lifespan":
            await receive()
            await send({"type": "lifespan.startup.complete"})
            await receive()
            await send({"type": "lifespan.shutdown.complete"})
            return
        assert self.app is not None
        await self.app(scope, receive, send)


def _values(settings: Settings) -> dict[str, str]:
    def text(value: object) -> str:
        return "" if value is None else str(value).lower() if isinstance(value, bool) else str(value)

    return {k: text(v) for k, v in settings.model_dump().items() if k not in _NOT_SENT}


class RustServer:
    def __init__(self, binary: str) -> None:
        self.current = _Current()
        self.served: Counter[tuple[str, str]] = Counter()
        env = {k: v for k, v in os.environ.items() if k not in {"PORT", "LEGACY_URL"}}
        if not os.environ.get("RUST_ONLY"):
            env["LEGACY_URL"] = self._python()
        self.first = _values(get_settings())
        self.process = subprocess.Popen(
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

    def _read_log(self) -> None:
        assert self.process.stdout is not None
        for line in self.process.stdout:
            entry = json.loads(line)
            if entry.get("level") == "ERROR":
                print(line, end="")  # pytest shows it with the failing test
            self.log.append(line)

    def match(self, settings: Settings) -> None:
        """The settings the test has now, there too."""
        now = _values(settings)
        changed = {key: value for key, value in now.items() if value != self.first[key]}
        if changed != self.sent:
            self.http.post("/api/test/settings", json=changed).raise_for_status()
            self.sent = changed

    def reset(self) -> None:
        self.http.post("/api/test/reset").raise_for_status()

    def saw(self, response: httpx2.Response) -> None:
        by = response.headers.get("x-served-by", "?")
        route = _IDS.sub("/…", response.request.url.path)
        self.served[(by, f"{response.request.method} {route}")] += 1


server = RustServer(BINARY) if BINARY else None


def client_for(running: RustServer) -> Callable[..., httpx2.Client]:
    """What stands in for Starlette's `TestClient`."""

    class RustClient(httpx2.Client):
        __test__ = False  # pytest takes a `Test…` name for a test

        def __init__(self, app: FastAPI, headers: dict[str, str] | None = None, **_: Any) -> None:
            self.app = app
            running.current.app = app
            sent = {"user-agent": "testclient"} | (headers or {})
            super().__init__(
                base_url=running.url, headers=sent, follow_redirects=True, timeout=60
            )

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

    app.main.create_app = create_app
    ratelimit.reset_limits = reset_both
    fastapi.testclient.TestClient = client_for(running)  # type: ignore[assignment, misc]


def summary() -> list[str]:
    if server is None:
        return []
    passed_on = sorted(route for (by, route) in server.served if by != "rust")
    here = sum(1 for (by, _) in server.served if by == "rust")
    return [f"Rust answered {here} routes; passed on to Python: {len(passed_on)}", *passed_on]
