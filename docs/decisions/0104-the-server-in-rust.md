# 0104. The server in Rust, one process, a request costs its trips

**Status:** accepted for the branch, 25 December 2026; production still runs Python until
`docs/rust/cutover.md` is done.

## Context
The app was slow. Measured: production's server is 7.2 ms from its database, and a screen asked up to
30 questions one after another. That waiting, not Python's speed, was most of the slowness. Python
added 20–50 ms of CPU a request on a shared CPU, 174 MB for the web process, 8 s to start, and a second
machine of 1 GB for assessing recordings.

## Decision
- **One Rust program** for the API, the web app's files and assessing recordings
  (`docs/rust/architecture.md`). Queries that don't depend on each other share one trip.
- **The API doesn't change.** The Python HTTP tests are the judge of it, run against both servers.
- **The web app stays in TypeScript.** It is a page in a browser: its slowness was in what it waited
  for (ADR 0103). In Rust it would be larger to download, and harder to redesign.
- **Real requests before the switch**: shadow mode, in a transaction that is always undone.

## Not done
- Rewriting the queries' SQL into a new schema: both servers must run on one database, or there is no
  way back.
- An ORM or checked SQL (`sqlx`): the tests run every query against a real Postgres already.

## Consequences
- Measured on the same data: typical answers 5–10 times sooner, 0 differences in about 23,000 answers.
- A second language in the repository until Python goes, and every database change made in both.
- Compiling: CI compiles once and caches it (`docs/rust/ci.md`).
