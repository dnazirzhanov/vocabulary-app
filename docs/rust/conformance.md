# How we know it behaves the same

Three proofs, each catching what the others can't.

## 1. The same tests, asked of both
`backend/tests` talks HTTP. With `RUST_SERVER=<path to slovar>` the same tests talk to the Rust server
instead (`backend/tests/rust_server.py`):
```sh
cd server && cargo build && cd ../backend
RUST_SERVER=$PWD/../server/target/debug/slovar uv run pytest tests/test_groups.py
```
- `monkeypatch.setattr(get_settings(), …)` and fakes for DeepSeek, OpenAI, Azure, YouTube and push
  reach it too: the harness runs stand-in servers and points it at them. Nothing real is ever called.
- What the server logged as a warning or an error is printed with a failing test.
- A test that replaces the inside of the Python process proves nothing about Rust. It is listed in
  `tests/rust_exempt.txt`, with the test that proves the same for Rust. Never add a line without one.
- Tests of Rust alone (release, shadow, shutdown): `tests/test_rust_server.py`.

**Write new API tests here**, in Python, once: they hold for both while both exist, and need no
rebuild when the server's insides change.

## 2. The same answers on real-shaped data
```sh
python3 .claude/skills/verify/scripts/compare.py --database <a copy> http://localhost:8301 http://localhost:8302 --learners 200
```
Every screen for many learners, compared field by field, with the time and the database's CPU of each.
Run it after changing a query. It found what no test had: `null` inside JSON columns, a rounding at
0.15, a query that read everyone's decks.

## 3. The same answers to real requests
Shadow mode, the first step to production: `cutover.md`.
