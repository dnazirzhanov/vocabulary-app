# CI: a verdict in minutes

Two rules: **compile once, test side by side.** `.github/workflows/ci.yml` is the whole of it.

- `build` makes the server's program. Its cache key is everything it is made of, so a change to the
  web app or the docs compiles nothing and the tests start at once.
- `api` asks the backend suite of both servers in four parts; `e2e` runs the browser suite in five,
  against the Rust server, with no Python. The parts are worked out from the files, so a new test
  file needs no change here.
- `image` builds what production runs and starts it with 256 MB: release twice, health, a page,
  a refusal, ffmpeg, yt-dlp, a clean stop (`server/tools/smoke.sh`).
- `passed` is the one verdict to look at.

Before this shape a verdict took 11 minutes; `docs/rust/STATUS.md` has today's number.

Kept on purpose:
- Nothing is installed with `apt`: its mirror once hung for ten minutes.
- No test is retried by itself. One that fails now and then is a finding: the first two were a real
  race in «Планы» and a test that had only ever passed by looking too early.
- When it gets slow again, look at the slowest job's slowest step before adding parts:
  `gh run view <id> --json jobs`.
