# Slovar: working rules

English vocabulary app for Russian-speaking learners (and teachers' groups):
- **Server:** `server/`, Rust + Postgres (Supabase). **Read `docs/rust/architecture.md` first.**
- **Production still runs `backend/`** (Python, FastAPI) until `docs/rust/cutover.md` is done. A change
  to the API is made in both, proven by the same tests.
- **Web app:** `web/`, React/Vite, also shipped as an Android app via Capacitor.
- **Offline-first:** the device keeps decks and lessons in IndexedDB and syncs through an outbox.

## Where things are
| For | Read |
|---|---|
| the state of the Rust rewrite | `docs/rust/STATUS.md` |
| how the server is built, and its rules | `docs/rust/architecture.md` |
| adding or changing an endpoint | skill `server` |
| changing how the app looks | skill `learning-app-design`, `docs/design.md` |
| checking a change | skill `verify` |
| several agents at once | skill `parallel-work` |
| why something is as it is | `docs/decisions/` (one page each) |
| deployment, Android, backups | `docs/deploy.md`, `docs/android.md`, `docs/backups.md` |

## How work is done
- **Understand first.** Read the code a change touches, propose a short plan for anything
  substantial, and verify behaviour with evidence (commands and their results), not assumptions.
- **Tests:**
  - meaningful tests for every change; never weaken a test to make it pass;
  - for a bug fix, show the new test fails with the old behaviour;
  - a test that fails now and then is a finding, not noise.
- **Before a commit:** `python3 .claude/skills/verify/scripts/verify.py`; before a PR also `e2e.py --rust`.
- **End a task** with **What changed / Why / Verification / Risks / Next steps.**
- **Git:**
  - one PR per milestone; **merge only when the owner says "merge"**, deploy only on "deploy";
  - verify CI on the exact commit before merging and before deploying;
  - before a push: `python3 .claude/skills/verify/scripts/secrets.py && git push` (the repository is public);
  - stage paths by name, never `git add -A` (build folders and recordings have slipped in);
  - keep branches.

## Rules the code depends on
- **Interface text** exists in all six app languages (`web/src/i18n/{ru,en,ky,kk,uz,tg}.ts`); the
  unit tests fail on a missing, untranslated or unused key.
- **Server-side people-facing text** lives in `server/crates/app/src/locale.rs` and
  `backend/app/core/locale.py`; tests refuse it elsewhere.
- **New database tables** enable row-level security in their migration (`test_no_public_access`).
- **Migrations** stay backward-compatible with the running production version. Until the cutover each
  is written twice: Alembic's, and `server/migrations/` (with `ALEMBIC_HEAD` in `kit/src/migrate.rs`).
- **Offline:** don't change how the outbox, the study pack or the service worker behave without a
  test in the `offline` Playwright project.
- **Tabs open at once** (ADR 0107): a tab's data starts from `recall`, is asked for with `ask` and
  warmed in `warmTabs`; a lazy tab screen uses `preloadable`, not `lazy`. `e2e/instant-tabs.spec.ts`
  checks every tab.
- **Production:**
  - Fly app `slovar-kg` (Stockholm, next to Supabase `eu-north-1`); production Supabase is
    `xlhiwcabkwgojbfhurmp`, never the development project;
  - secrets never go in the repo or in chat.
