#!/usr/bin/env python3
"""The browser tests against THIS checkout, built as in CI, on its own free ports and with fresh
databases, so another checkout's servers are never tested by mistake. All of them run as two halves,
side by side if the computer has room, else in turn; a chosen few run as one. Arguments go to Playwright.

    python3 .claude/skills/verify/scripts/e2e.py speaking     # specs whose name has "speaking"
    python3 .claude/skills/verify/scripts/e2e.py              # all of them
    python3 .claude/skills/verify/scripts/e2e.py --rust ...   # the same, asked of the Rust server
"""

import os
import re
import shutil
import socket
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(
    subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
)
BACKEND, WEB, SERVER = ROOT / "backend", ROOT / "web", ROOT / "server"
WORKERS = 3  # browsers per part; more made the server refuse work (max_requests_in_flight)


def free_bases(count: int) -> list[int]:
    """The first of three free ports in a row, `count` times."""
    found: list[int] = []
    for base in range(8100, 9000, 10):
        try:
            for port in range(base, base + 3):
                for family, host in ((socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")):
                    with socket.socket(family) as s:
                        s.bind((host, port))
        except OSError:
            continue
        found.append(base)
        if len(found) == count:
            return found
    sys.exit("Not enough free ports between 8100 and 9000.")


def database(base: int) -> str:
    # Named for this script and port only, so dropping it touches nobody's data.
    return f"vocab_e2e_run_{base}"


def prepare(base: int, rust: bool) -> dict[str, str]:
    name = database(base)
    env = os.environ | {
        "DATABASE_URL": f"postgresql+psycopg://localhost/{name}",
        "E2E_PORT": str(base),
        "DEEPSEEK_API_KEY": "",  # never a real model call (as backend/tests/conftest.py)
    }
    subprocess.run(["dropdb", "--if-exists", name], check=True, capture_output=True)
    subprocess.run(["createdb", name], check=True)
    cli = ["uv", "run", "python", "-m", "app.cli"]
    levels = [f"../content/{level}" for level in ("a1-a2", "b1-b2", "c1")]
    commands = [
        ["uv", "run", "alembic", "upgrade", "head"],
        [*cli, "load-content", *levels],
        [*cli, "load-shadowing", "../content/shadowing"],
    ]
    if rust:
        env["SLOVAR"] = str(SERVER / "target/debug/slovar")
        commands = [[env["SLOVAR"], "release"]]
    for cmd in commands:
        done = subprocess.run(cmd, cwd=BACKEND, env=env, text=True, capture_output=True)
        if done.returncode:
            sys.exit(f"{cmd}\n{done.stdout[-3000:]}\n{done.stderr[-3000:]}")
    return env


def play(base: int, args: list[str], rust: bool) -> tuple[int, str]:
    done = subprocess.run(
        ["npx", "playwright", "test", f"--workers={WORKERS}", f"--output=test-results/{base}", *args],
        cwd=WEB, env=prepare(base, rust), text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    # The tests that passed are only counted; what failed is shown.
    lines = [x for x in done.stdout.splitlines() if not re.match(r"\s*✓", x) and "[WebServer]" not in x]
    return done.returncode, "\n".join(lines[-150:])


def main() -> int:
    start = time.monotonic()
    rust = "--rust" in sys.argv
    args = [a for a in sys.argv[1:] if a != "--rust"]
    if rust:
        subprocess.run(["cargo", "build", "-q"], cwd=SERVER, check=True)
    # Only options, no spec chosen: everything, in halves.
    parts = [args] if any(not a.startswith("-") for a in args) else [
        [*args, "--shard=1/2"], [*args, "--shard=2/2"]
    ]
    bases = free_bases(len(parts))
    # On a busy computer (another checkout's work) both halves at once made tests time out.
    load, cpus = os.getloadavg()[0], os.cpu_count() or 4
    at_once = len(parts) if load < cpus / 2 else 1
    if at_once < len(parts):
        print(f"The computer is busy (load {load:.0f} on {cpus} cores): one half after the other.")
    print(f"Testing {ROOT} on ports {', '.join(map(str, bases))}", flush=True)
    try:
        with ThreadPoolExecutor(at_once) as pool:
            results = list(pool.map(lambda base, part: play(base, part, rust), bases, parts))
    finally:
        for base in bases:
            subprocess.run(["dropdb", "--if-exists", "--force", database(base)], capture_output=True)
            shutil.rmtree(WEB / "node_modules/.e2e" / str(base), ignore_errors=True)
    for _, out in results:
        print(out)
    passed = sum(int(n) for _, out in results for n in re.findall(r"^\s*(\d+) passed", out, re.M))
    ok = all(code == 0 for code, _ in results)
    print(f"{'PASSED' if ok else 'FAILED'}: {passed} passed, in {time.monotonic() - start:.0f} s")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
