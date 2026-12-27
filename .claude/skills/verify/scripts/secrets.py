#!/usr/bin/env python3
"""Looks for secrets in the commits not pushed yet. The repository is public: once pushed, a secret is
out, whatever is deleted later. Exit code 0 only if it looked at everything and found nothing.

    python3 .claude/skills/verify/scripts/secrets.py && git push
"""

import re
import subprocess
import sys
from pathlib import Path

SHAPES = {
    "an API key": r"\bsk-[\w-]{16,}|\bsb_secret_\w{8,}|\bAKIA[0-9A-Z]{16}",
    "a signed token": r"\beyJ[\w-]{20,}\.[\w-]{10,}",
    "a private key": r"-----BEGIN [A-Z ]*PRIVATE KEY",
    "a Fly or GitHub token": r"\bFlyV1 \S{20}|\bfo1_\w{16}|\bgh[pousr]_\w{20}|\bgithub_pat_\w{20}",
    "a database password": r"postgres(?:ql)?(?:\+psycopg)?://[^\s:@/]+:(?!vocab@)[^\s@{$]{6,}@(?!localhost|host)[\w.-]+\.\w+",
}
# Made up, to test the scripts that read such things.
MADE_UP = {"scripts/test-db-url.sh"}
LOCAL = re.compile(r"\s*(?:export\s+)?([A-Z_]*(?:KEY|TOKEN|SECRET|PASS|URL)[A-Z_]*)=[\"']?([^\"'\s]{16,})")


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True, errors="replace").stdout


def main() -> int:
    # What this computer's own .env files hold, in every checkout.
    ours: dict[str, str] = {}
    for line in git("worktree", "list", "--porcelain").splitlines():
        env = Path(line.removeprefix("worktree ")) / ".env"
        if line.startswith("worktree ") and env.exists():
            for name, value in LOCAL.findall(env.read_text()):
                public = "PUBLIC" in name or "PUBLISHABLE" in name or "localhost" in value
                if not public and not value.endswith(".supabase.co"):
                    ours[value] = name

    found, looked, commit, file = [], 0, "", ""
    for line in git("log", "-p", "--format=commit %h", "HEAD", "--not", "--remotes").splitlines():
        if line.startswith("commit "):
            commit = line[7:]
        elif line.startswith("+++ "):
            file = line[6:]
        elif line.startswith("+") and file not in MADE_UP:
            looked += 1
            found += [(commit, file, what) for what, shape in SHAPES.items() if re.search(shape, line)]
            found += [(commit, file, f"the value of {name} from .env") for value, name in ours.items() if value in line]
    for commit, file, what in sorted(set(found)):
        print(f"{commit} {file}: {what}")  # never the value itself
    print(f"{'FOUND' if found else 'Nothing found'} in {looked} new lines")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
