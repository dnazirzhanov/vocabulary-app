# Rust rewrite: status

State: IN PROGRESS. Branch `rust-rewrite`, based on `speaking-recovery` (PR #179, not merged).

## Rules from the owner
Not merged, not deployed, no production writes, no secrets in the repo or chat. The old Python app
stays until the Rust one is proven with copies of real requests.

## Measured before starting (25 Dec 2026)
- App server to production database: 7.2 ms a round trip (median of 30), Supabase pooler, session mode.
- Queries per request (local, one learner): decks/library 30, progress/decks 27, decks/mine 23,
  mentor/coach 21, groups 19, sync/decks 11, progress 7. At 7.2 ms each, the waiting is the slowness.
- Python web process: 174 MB resident. The worker has its own 1 GB machine. Database: 23 MB.
- New connection to slovar-kg.fly.dev from the owner's computer: about 220 ms to first byte, about 70 ms of it after TLS.
- Web: `App.tsx` shows nothing until `/me` and `/decks` answer, though the device has both saved.
- CI on 24 Dec: e2e 10 min 53 s, backend 4 min 9 s, image 2 min 10 s, web 1 min 12 s.

## Plan
1. `server/`: Cargo workspace. Rust answers what is ported and passes the rest to Python (strangler).
2. The existing Python HTTP tests run against the Rust server: they are the judge.
3. Port by feature, hottest first; one or two database trips per request.
4. Worker, CI, docs, skills, shadow-traffic tool, web start from saved data.

## Done
- `core`: scheduling, lesson queue, spelling, ladder, pace, promise, names; proven against
  `web/src/study/vectors.json`.
- `kit`: settings, database (trips counted), sign-in, input, limits, HTTP around every request.
- `app`: lessons, pace, progress, library, deck page, words, glossary, profile, promise, card reports,
  client errors, health, the web app's files.
- Conformance: `RUST_SERVER=../server/target/debug/slovar uv run pytest tests/...` asks the Python
  HTTP tests of the Rust server (`backend/tests/rust_server.py`). It lists what is still passed on.

## Next
Decks (writing), groups, sync, group tests, tasks, readings, push and reminders, cleanup, schedule,
mentor, shadowing, speaking, writing, the worker; then CI, docs, shadow traffic, web start.
