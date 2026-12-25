# The server: how it is built, and why

One program, `slovar`, serves the web app's files, answers the API and assesses recordings. It
replaced two Python processes (ADR 0104). This page is what to know before changing it; the *how* of
an everyday change is the skill `.claude/skills/server`.

## What decides the speed
- **The database is 7 ms away** (measured from production). A request costs its *trips* there, not
  its queries and not its CPU. The Python app made up to 30 trips a screen: 200 ms of waiting.
- So: queries that don't need each other's answers go together, `together!(a, b, c)?`, and share one
  trip. `BEGIN` and savepoints go along with the next query. Most screens take 1–3 trips.
- Ask the database once for many (`= ANY($1)`), never once per row.
- CPU is 0.3–2 ms a request and memory about 25 MB; neither is worth making code harder to read for.

## Layout
```
server/
  crates/core   the rules: scheduling, lessons, spelling, promise… No I/O, no clock, no async.
  crates/kit    what every feature stands on: database, sign-in, input, errors, limits, log, settings
  crates/app    the features, one folder or file each, and main.rs, router.rs, locale.rs
  migrations/   NNNN_what.sql, forward only, built into the program
  tools/        smoke.sh (the image), english/ (the word lists' source)
```
- `core` knows nothing of the others; `kit` knows `core`; a feature knows both. A rule that the web
  app has too (lessons work offline) is in `core`, proven against `web/src/study/vectors.json`.
- **A feature is its own place**: `pub fn routes()`, its handlers, its SQL, its shapes. Two people on
  two features touch no common file but one line of `router.rs` and one of `main.rs`.
- Content, questions, readings, prompts and migrations are built into the program: the image is one
  file, and the program can't meet a version of them it wasn't tested with.

## One request
`kit::http::around` gives it a number, a place among those in flight (over `MAX_REQUESTS_IN_FLIGHT`:
503 `server_busy`, which the web app retries), a log line and security headers. A handler takes:
- `Cx`: the learner, the moment (`cx.now`, never the clock), their zone, one database connection;
- `Body<T>`, `Query<T>`, `Path<T>`: checked input. A shape says its own limits (`Text<1, 80>`,
  `Int<0, 6>`), so a handler starts with values that are right.

It returns `Result<Json<T>>`; `?` turns any failure into the API's error shape. A failure of ours is
500 `internal`, logged with its cause; the learner never sees that.

Waiting for OpenAI, Azure or DeepSeek happens inside `cx.outside(…)`, which gives the connection back
meanwhile: eight slow answers would otherwise stop everyone's lessons.

## Rules the compiler and the tests keep
| Rule | Kept by |
|---|---|
| no `unsafe`, no `todo!`, no printing | lints in `server/Cargo.toml` |
| no future over 8 KB (a deep one overflowed the stack) | `large_futures`; `together!` boxes each query |
| people-facing text only in `locale.rs`, in six languages | a test in `main.rs`; the type holds all six |
| a new table has row-level security | `backend/tests/test_no_public_access.py` |
| the API behaves as before | the whole Python HTTP suite (`conformance.md`) |
| a panic ends one request, not the server | `panic = "unwind"`, caught in `http` |

## Settings
`kit/src/settings.rs` lists every one with its default; the environment sets them. The names are the
Python app's, so its secrets in Fly work unchanged.

## Recorded answers
The queue is a table (`speaking_jobs`). `SPEAKING_AT_ONCE` hands take from it with
`FOR UPDATE SKIP LOCKED` and are woken when one is added, so an answer starts at once. A job whose
server died is taken again after 10 minutes, three times at most. `0` leaves the queue to another
process.

## Different from Python on purpose
- The coach's calendar understands «tomorrow» as well as a date.
- A recording job abandoned by a stopped server is retaken (it stayed "running" for ever).
- Deleting an account deletes its recordings too.
- There is no `language_tool_url`: nothing used it.

## Known and open
- TLS to the database is encrypted but its certificate isn't checked, as the Python app does today.
- Limits are counted in the process (ADR 0044): one machine. Two would each allow the full number.
