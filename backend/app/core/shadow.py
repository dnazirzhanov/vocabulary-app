"""Copies of real requests for the Rust server (docs/rust/cutover.md): once a learner has their
answer, the same question is asked of the server at `SHADOW_URL`, and what differs is logged by its
place in the answer, never its content. That server changes nothing (`SHADOW=true` there); only
questions (GET) are copied. Whatever happens to a copy, the learner notices nothing.
"""

import asyncio
import json
import re
import time
from datetime import timedelta
from typing import Any

import httpx2
from starlette.types import ASGIApp, Message, Receive, Scope, Send

from app.core.logging import logger
from app.core.same import differences

# Recordings and pictures, made-to-order sound (it costs money), and what isn't a learner's.
LEFT_OUT = re.compile(r"/api/(health|internal|pronunciation|docs|openapi)|/audio$")
PASSED = {b"authorization", b"x-time-zone", b"x-dev-user", b"x-dev-now", b"if-none-match"}
IDS = re.compile(r"[0-9a-f]{8}-[0-9a-f-]{27}|(?<=/)[a-z]+-[0-9a-f][^/]*")
AT_ONCE = 4  # more at the same moment aren't copied: the learners' own come first
MOST_BYTES = 2_000_000
APART = timedelta(seconds=30)


class Shadow:
    def __init__(self, app: ASGIApp, url: str, transport: Any = None) -> None:
        self.app = app
        self.client = httpx2.AsyncClient(base_url=url, timeout=10, transport=transport)
        self.running: set[asyncio.Task[None]] = set()

    async def __call__(self, scope: Scope, receive: Receive, send: Send) -> None:
        path = scope.get("path", "")
        copied = (
            scope["type"] == "http"
            and scope["method"] == "GET"
            and path.startswith("/api/")
            and not LEFT_OUT.search(path)
            and len(self.running) < AT_ONCE
        )
        if not copied:
            await self.app(scope, receive, send)
            return
        started = time.perf_counter()
        status, body = 0, bytearray()

        async def keep(message: Message) -> None:
            nonlocal status
            if message["type"] == "http.response.start":
                status = message["status"]
            elif len(body) <= MOST_BYTES:
                body.extend(message.get("body", b""))
            await send(message)

        await self.app(scope, receive, keep)
        took = time.perf_counter() - started
        # Turned away for being busy: a copy would only add to it.
        if status != 503 and len(body) <= MOST_BYTES:
            task = asyncio.create_task(self.ask(scope, status, bytes(body), took))
            self.running.add(task)
            task.add_done_callback(self.running.discard)

    async def ask(self, scope: Scope, status: int, body: bytes, took: float) -> None:
        query = scope["query_string"].decode()
        path = scope["path"] + (f"?{query}" if query else "")
        headers = [(name, value) for name, value in scope["headers"] if name in PASSED]
        started = time.perf_counter()
        try:
            answer = await self.client.get(path, headers=headers)
            theirs = {"status": answer.status_code, "body": _read(answer.content)}
        except httpx2.HTTPError as error:
            theirs = {"status": 0, "body": type(error).__name__}
        took_there = time.perf_counter() - started
        found = differences({"status": status, "body": _read(body)}, theirs, APART)
        where = sorted({at for at, _, _ in found})
        logger.log(
            30 if found else 20,
            "shadow",
            extra={
                "fields": {
                    "path": IDS.sub("{id}", scope["path"]),
                    "same": not found,
                    "status": [status, theirs["status"]],
                    "where": where[:8],
                    "ms": [round(took * 1000, 1), round(took_there * 1000, 1)],
                }
            },
        )


def _read(body: bytes) -> Any:
    try:
        return json.loads(body) if body else None
    except ValueError:
        return f"{len(body)} bytes"
