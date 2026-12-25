---
name: verify
description: Proves a change to this app works, fast and without skipping anything. Use after writing or changing any code here, before saying it is done, before a PR, a merge or a deploy, and whenever the user asks to test, check or verify. Gives the order of checks, the parallel scripts that run them, and what counts as proof.
---

# Verify

A change is done when there is evidence that it works, not when the code looks right. Speed comes
from order and from running things side by side, never from leaving a check out.

## The loop
1. **Before coding, say how you will know it works**: the test, the page or the query that shows it.
2. **While coding, run only what you touched** (seconds):
   - server: `cd server && cargo clippy --all-targets -- -D warnings && cargo test`
   - its API, or the Python one (leave out `RUST_SERVER`): `cd backend &&
     RUST_SERVER=$PWD/../server/target/debug/slovar uv run pytest -q -o faulthandler_timeout=30 tests/test_<area>.py`
   - web logic: `cd web && node --test src/<path>.test.ts`
   - a screen: `python3 .claude/skills/verify/scripts/e2e.py --rust <spec name>`
3. **For a bug, see the test fail first** without the fix, then pass with it.
4. **When the change is complete, run everything once**:
   - `python3 .claude/skills/verify/scripts/verify.py`: lint, format, types, unit tests of
     both sides, and the whole backend suite in four groups, asked of both servers. It fails if any
     test was left out.
   - `python3 .claude/skills/verify/scripts/e2e.py --rust`: all browser tests against the Rust server
     (without `--rust`: the Python one), in two halves, side by side only when the computer has room.
   - A query changed: `compare.py` too (`docs/rust/conformance.md`), every screen for many learners.
   - Run it in the background and do work that changes no code meanwhile: the ADR, the PR's text.
   - Run the two one after the other: together they overload the computer, and tests time out.
5. **Changed code after that?** Run the affected tests, and `verify.py` again. Repeat all browser
   tests only if the change can reach other screens.
6. **CI on the exact commit** is the last gate before a merge and before a deploy (CLAUDE.md).
7. **After a deploy, look at the real thing**: health, and the behaviour that was changed.

## When something fails or hangs
- Read the failure before running again. A rerun that passes proves nothing until you know why it
  failed. Playwright keeps the page's snapshot in `web/test-results/**/error-context.md`.
- Timeouts in tests the change doesn't touch, on a busy computer (`uptime`: load above the number of
  cores): run those specs again by name once it is quiet, and report both runs.
- Never weaken, skip or lengthen a test to get it green.
- A hang is a finding. `faulthandler_timeout` prints where it stands; on 24 December 2026 it was a
  real deadlock in the speaking worker, not a slow test.
- Does it fail on `main` too? Then say so, and report it separately.

## Traps here
- **Several checkouts share this computer.** Plain `npx playwright test` reuses whatever listens on
  ports 5173 and 8000, which may be another checkout's code. `e2e.py` has its own ports and database.
- Two backend runs on one database wipe each other's data. `verify.py` gives each group its own.
- `.env` holds real keys. The scripts and `conftest.py` blank DeepSeek's; keep new tests off real
  services.

## Reporting
Say what ran, how many passed, and what was not checked. If a step was skipped, say which and why.
