#!/usr/bin/env python3
"""Every check except the browser tests, side by side: lint, format, types, web unit tests, and the
whole backend suite in groups, each on its own local database: once asked of the Python app and once
of the Rust server. Exit code 0 only if all passed and the groups together ran every test there is.

    python3 .claude/skills/verify/scripts/verify.py            # everything
    python3 .claude/skills/verify/scripts/verify.py --quick    # without the backend suite
"""

import fcntl
import os
import re
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(
    subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
)
BACKEND, WEB, SERVER = ROOT / "backend", ROOT / "web", ROOT / "server"
BINARY = SERVER / "target/debug/slovar"
GROUPS = 4  # the backend suite's parts
AT_ONCE = max(2, (os.cpu_count() or 4) - 2)  # leaves the computer usable
LIMIT_S = 600  # a part still running after this has hung
PYTEST = ["uv", "run", "pytest", "-o", "addopts=", "-p", "no:warnings"]


def run(name: str, cmd: list[str], cwd: Path, env: dict[str, str] | None = None) -> tuple[str, int, str]:
    start = time.monotonic()
    try:
        done = subprocess.run(
            cmd, cwd=cwd, env=os.environ | (env or {}), text=True, timeout=LIMIT_S,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        code, out = done.returncode, done.stdout
    except subprocess.TimeoutExpired as late:
        raw = late.stdout or b""
        code, out = 124, (raw.decode(errors="replace") if isinstance(raw, bytes) else raw) + "\nHUNG"
    print(f"{'ok  ' if code == 0 else 'FAIL'} {name:<15} {time.monotonic() - start:5.0f} s", flush=True)
    return name, code, out


def groups() -> list[list[str]]:
    """The test files in groups of about the same number of tests."""
    sizes = {
        str(f.relative_to(BACKEND)): len(re.findall(r"^\s*(?:async )?def test_", f.read_text(), re.M))
        for f in (BACKEND / "tests").rglob("test_*.py")
    }
    parts: list[tuple[int, list[str]]] = [(0, []) for _ in range(GROUPS)]
    for file, size in sorted(sizes.items(), key=lambda item: -item[1]):
        i = min(range(GROUPS), key=lambda n: parts[n][0])
        parts[i] = (parts[i][0] + size, [*parts[i][1], file])
    return [files for _, files in parts]


def main() -> int:
    if sys.argv[1:2] == ["--files"]:  # for CI: the files of one part, "2" of the parts
        print(" ".join(groups()[int(sys.argv[2]) - 1]))
        return 0
    lock = open(Path(tempfile.gettempdir()) / "vocab-verify.lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("Another verify is running (they share the test databases). Wait for it.")
        return 2

    jobs = [
        ("ruff", ["uv", "run", "ruff", "check", "."], BACKEND, None),
        ("ruff format", ["uv", "run", "ruff", "format", "--check", "."], BACKEND, None),
        ("mypy", ["uv", "run", "mypy", "."], BACKEND, None),
        ("eslint", ["npm", "run", "-s", "lint"], WEB, None),
        ("prettier", ["npm", "run", "-s", "format:check"], WEB, None),
        ("tsc", ["npm", "run", "-s", "typecheck"], WEB, None),
        ("web unit", ["npm", "test"], WEB, None),
        ("rustfmt", ["cargo", "fmt", "--check"], SERVER, None),
        # One after the other: cargo lets only one build at a time.
        ("rust", ["sh", "-c", "cargo clippy -q --all-targets -- -D warnings && cargo test -q"], SERVER, None),
    ]
    if "--quick" not in sys.argv:
        built = run("rust build", ["cargo", "build", "-q"], SERVER)
        if built[1]:
            print(built[2][-6000:])
            return 1
        servers = {"backend": ("part", {}), "rust-server": ("rust", {"RUST_SERVER": str(BINARY)})}
        for kind, (suffix, extra) in servers.items():
            for i, files in enumerate(groups(), 1):
                name = f"vocab_test_{suffix}{i}"
                exists = subprocess.run(["psql", "-qtAc", "select 1", name], capture_output=True)
                if exists.returncode:
                    subprocess.run(["createdb", name], check=True)
                env = {"TEST_DATABASE_URL": f"postgresql+psycopg://localhost/{name}"} | extra
                cmd = [*PYTEST, "-q", "-o", "faulthandler_timeout=120", *files]
                jobs.insert(0, (f"{kind} {i}/{GROUPS}", cmd, BACKEND, env))

    start = time.monotonic()
    with ThreadPoolExecutor(AT_ONCE) as pool:
        results = list(pool.map(lambda job: run(*job), jobs))
    failed = [r for r in results if r[1] != 0]
    for name, _, out in failed:
        print(f"\n===== {name}\n{out[-6000:]}")

    if "--quick" not in sys.argv:
        ran = {
            kind: sum(
                int(n)
                for name, _, out in results if name.startswith(kind)
                for n in re.findall(r"(\d+) (?:passed|failed|skipped|xfailed|errors?)\b", out.splitlines()[-1])
            )
            for kind in servers
        }
        listed = subprocess.run([*PYTEST, "--collect-only", "-q"], cwd=BACKEND, text=True, capture_output=True)
        found = re.search(r"(\d+) tests? collected", listed.stdout)
        total = int(found[1]) if found else -1
        print("\n" + ", ".join(f"{kind} tests: {n} ran of {total}" for kind, n in ran.items()))
        if set(ran.values()) != {total}:
            failed.append(("count", 1, ""))
    print(f"{'FAILED' if failed else 'ALL PASSED'} in {time.monotonic() - start:.0f} s")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
