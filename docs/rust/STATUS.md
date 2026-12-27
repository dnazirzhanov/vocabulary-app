# Rust rewrite: status

**State, 27 December 2026: the server is complete, with what went live since it was made (ADR 0105,
0106). Production still runs Python.** Next: the trial with copies of real requests.

## Done
- Every endpoint and the recording worker, in one program. Python is not needed to run the app.
- The Python HTTP suite passes on both servers; the browser suite passes against Rust with no Python.
- `compare.py`: 0 differences in about 23,000 answers (1,000 learners, a copy of development data).
- Shadow mode on both sides (`cutover.md`), the production image, Fly's settings, CI.
- The app opens from the device (ADR 0103).

## Measured (this computer, the same data; the live app is `7.2 ms` from its database)
| | Python | Rust |
|---|---|---|
| `/me` | 32 ms | 0.9 ms |
| the decks at home | 17 ms | 2.3 ms |
| statistics | 31 ms | 3.3 ms |
| sending a 10-answer lesson | 98 ms | 9 ms |
| **40 students at once**, ¼ CPU, database 7.2 ms away: typical wait | 1–2.5 s | 0.11 s |
| — refused or failed requests | 234 of 597 | 0 |
| CPU a request in that test | 30 ms | 1.8 ms |
| Memory in that test | 136 MB | 21–25 MB |
| Start | 8 s | 0.3 s |

In CI, the production image is ready 96 ms after it is started and takes 12 MB; it is 274 MB, most of
it ffmpeg and yt-dlp. CI's verdict: 11 min 8 s before, 4 min 15 s with cold caches now.

## Not proven yet
- Real calls to OpenAI, Azure, DeepSeek, Supabase's storage and Web Push from Rust: tests use
  stand-ins (YouTube's captions were fetched for real). The shadow doesn't cover these. Try each once by hand after the switch (`cutover.md`, step 3).
- Production's own numbers: these are from a laptop.

## Next
1. `cutover.md` step by step, from the trial; the owner says when to switch.
2. Before Python is removed, a home for what only its command line does: `build-reading` (the reading
   library from its sources), `validate-content`, `wording-reports`, `mentor-metrics`, `vapid-keys`,
   `seed-classmates`; the tests' harness runs in Python and stays.
3. `backend/loadtest` and the backup scripts work with both already.

## Rules from the owner
No switch without the owner's word, no production writes, no secrets in the repo or chat. The old Python app
stays until the Rust one is proven with copies of real requests.
