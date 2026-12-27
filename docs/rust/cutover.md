# From Python to Rust in production

Each step can be undone in a minute, and none starts before the one above it is clean.
Every command here is for the owner, or for an agent the owner has told to deploy.

## 0. Before
- The branch is merged and CI is green on that exact commit.
- `scripts/backup.sh` ran last night (GitHub → Actions → Backup).

## 1. Shadow: real requests, no effect
A second, private server answers copies of what learners ask, in a transaction that is always undone.
```sh
# The Python app first, as in docs/deploy.md: the part that sends the copies is in it from this commit.
fly deploy --config fly.toml --ha=false
fly apps create slovar-shadow
# The same secrets as slovar-kg (scripts/fly-secrets.sh asks for them; the app's name is its argument).
scripts/fly-secrets.sh slovar-shadow
# And the same choices of who sees what, or the answers differ for that reason alone:
fly secrets set --app slovar-shadow READING_TESTERS=… SPEAKING_TESTERS=… WRITING_TESTERS=… MENTOR_TESTERS=… CONTENT_EDITORS=… VAPID_PUBLIC_KEY=…
fly deploy --config server/fly.shadow.toml --ha=false
fly secrets set SHADOW_URL=http://slovar-shadow.internal:8000 --app slovar-kg   # restarts the Python app
```
Copies are of questions (GET) only, sent after the learner has their answer, four at a time at most.
About $2 a month while it runs.

**Read it** after a day of ordinary use:
```sh
fly logs --app slovar-kg --no-tail | python3 server/tools/shadow_report.py
```
It says how many were the same, where the others differ (places, never content), and both times.
- **Clean** means: at least 2,000 copies over two days that include a group's evening, no difference
  that isn't explained, no status 0 or 5xx.
- A difference is a bug until shown otherwise. Add the test that shows it, fix, deploy the shadow again.

What copies can't prove is writing. That stands on the tests, which cover every route that writes.

**Undo:** `fly secrets unset SHADOW_URL --app slovar-kg`.

## 2. Rehearse on a copy
Restore last night's backup into a scratch database, run `slovar release` on it twice, then
`compare.py` between both servers on it. The second release must change nothing.

## 3. Switch
At a quiet hour (06:00 Bishkek), with the running image's name at hand: `fly releases --image --app slovar-kg`.
```sh
fly deploy --config server/fly.toml --ha=false
fly secrets unset SHADOW_URL --app slovar-kg
```
The old worker's machine goes with this deploy (the new file names no such process): the server
assesses recordings itself. The migrations add one index and its own list of migrations; the Python app runs on them unchanged.

**Look at once:** `/api/health/ready`; sign in on a phone; one lesson to its end; one spoken answer to
its feedback; the log for `"level":"ERROR"`. The next morning: did reminders go out, did the nightly
cleanup finish, is Backup green.

**Undo, at any time:** `fly deploy --image <the old image> --config fly.toml --ha=false`, which brings the worker's
machine back too. Both servers read and write the same tables the same way.

## 4. After two calm weeks
- Try 256 MB: `fly scale memory 256`. The server takes 25 MB; watch `fly logs` for `Out of memory`
  while someone makes a shadowing exercise from YouTube (yt-dlp is the hungriest).
- Remove `slovar-shadow`, then the Python app: `STATUS.md` lists what must find a home first.
- From then on migrations are written only in `server/migrations`. Until then a change to the
  database is made in both (Alembic's, then `server/migrations`, and `ALEMBIC_HEAD` in `kit/src/migrate.rs`).
