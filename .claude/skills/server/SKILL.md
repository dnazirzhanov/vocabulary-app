---
name: server
description: How to add or change an API endpoint, a query, a rule or a migration in the Rust server (server/), in this codebase's way. Use before writing any Rust here, when porting something from backend/, and when a screen's answer is slow.
---

# Working on the server

Read `docs/rust/architecture.md` once. Then this is the way of an ordinary change.

## Setting up
```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"   # this Mac; the version comes from rust-toolchain.toml
cd server && cargo build                            # 1–2 minutes the first time, then seconds
DATABASE_URL=postgresql://localhost/vocab_dev ./target/debug/slovar
```
Only `DATABASE_URL` is needed; without `AUTH_MODE=jwt` anyone is let in as a development learner.
**Never point it at production.**

## The order
1. **The test first**, in `backend/tests/test_<feature>.py`: it holds for both servers. See it fail:
   `RUST_SERVER=$PWD/../server/target/debug/slovar uv run pytest tests/test_<feature>.py -k <name>`.
2. **The rule**, if there is one to think about, in `crates/core`: a plain function with unit tests, no
   database, the moment passed in. If the web app has it too, a case in `web/src/study/vectors.json`.
3. **The handler**, in its feature's file. Copy the nearest one: `crates/app/src/promise.rs` is a small
   whole feature (reads, writes, checked input).
4. `cargo clippy --all-targets -- -D warnings && cargo test && cargo fmt`, then the skill `verify`.
5. While Python is in production: the same change there, until `docs/rust/cutover.md` is done.

## A handler
```rust
async fn rename(cx: Cx, Path(id): Path<Uuid>, Body(body): Body<Rename>) -> Result<Json<Deck>> {
    let (deck, taken) = together!(mine(&cx.db, &cx.user, id), titled(&cx.db, &cx.user, &body.title))?;
    …
}
```
- **Trips are the cost** (7 ms each in production). Independent queries go in one `together!`; at most
  eight, nest for more. Never a query in a loop: `= ANY($1)`. Each request's log line says `trips`.
- **Failures in order**: `together!` answers with the first *written*, so put «not found» before «not allowed».
- **Writes**: `cx.db.begin(); … cx.db.commit().await?;`. One statement needs neither.
- **Time**: `cx.now` and `cx.today()` (the learner's own day), never the clock. In SQL a parameter used
  with an interval needs its type: `$2::timestamptz - interval '1 day'`.
- **Input**: the shape carries its limits (`Text<1, 80>`, `Int<0, 6>`), `#[serde(deny_unknown_fields)]`.
- **Another service** (DeepSeek, OpenAI, Azure): inside `cx.outside(…)`, with a limit on how often.
- **Text a person reads**: `locale.rs`, all six languages.
- **The log** has ids, counts and times, never what someone wrote.

## Things that have bitten
- A JSON column written by Python can hold JSON `null` as well as SQL NULL: read it as
  `Option<Jsonb<Option<T>>>`, or `nullif(col, 'null')`.
- Python's `round(x, 2)` is `slovar_core::rounded(x, 2)`; a plain `round()` differs at .5.
- `WHERE a = $1 OR b IN (…)` walks the whole table. Use `id = ANY(ARRAY(SELECT … UNION SELECT …))`.
- A big `async fn` that awaits others grows until a stack is full; clippy's `large_futures` says where.

## A migration
`server/migrations/NNNN_what.sql`, next number, never edited once merged. It must work with the version
already running: add, don't rename or drop; a new table enables row-level security; a new column is
nullable or has a default. Until the cutover, Alembic gets the same change and `ALEMBIC_HEAD`
(`kit/src/migrate.rs`) its new head.

## Slow?
Measure before changing: `compare.py` (skill `verify`) gives each screen's time and the database's CPU.
Look at the trips, then `EXPLAIN (ANALYZE, BUFFERS)` on real-shaped data, then the CPU. In that order.
