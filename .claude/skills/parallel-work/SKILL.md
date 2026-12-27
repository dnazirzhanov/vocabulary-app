---
name: parallel-work
description: How several agents or sessions work on this repository at the same time without getting in each other's way, and how one of them splits a task among others. Use before starting work beside another session, before delegating parts of a task, and when a merge conflicts.
---

# Several at once

## One session, one checkout
Two sessions in one folder overwrite each other. Each gets its own, from an up-to-date `main`:
```sh
git fetch origin && git worktree add ../vocabulary-app-<topic> -b <topic> origin/main
cd ../vocabulary-app-<topic> && (cd web && npm ci) && (cd backend && uv sync)
```
Look first: `git worktree list`. Never remove, reset or commit in a checkout you didn't make; its
uncommitted work is someone's.

Shared by all checkouts of this computer:
- **Ports and databases.** `verify.py` lets one run at a time; `e2e.py` finds free ports and makes its
  own database. For a server by hand, take a port of your own (`PORT=8317`) and a database of your own.
- **The processor.** Two full test runs at once make tests time out. Look at `uptime`.

## Splitting a task
A good part is **one feature, end to end**: its folder in `server/crates/app/src/`, its tests, its folder in
`web/src/`. The code is laid out so. A bad part is a layer ("all the SQL"): everyone waits for everyone.

These are touched by many, so settle them **before** splitting, in a first small commit by one hand:
| File | What to do |
|---|---|
| `server/crates/app/src/router.rs`, `main.rs` | one line a feature, in alphabetical order |
| `server/migrations/` | hand out the numbers beforehand |
| `server/Cargo.toml` (versions) | add dependencies first |
| `web/src/i18n/*.ts` | keys of one feature together, with its prefix |
| `web/src/lib/types.ts`, `api.ts` | agree the shapes of the answers first: then server and screen can be written side by side |
| `web/src/App.tsx` | one hand; it holds every screen |

## What to tell each one
A helper starts with nothing but what you write. Say:
1. the outcome, and the test or screen that shows it;
2. the folder that is theirs, and what they must not touch;
3. what to read: `CLAUDE.md`, the skill (`server`, `learning-app-design`), the ADR;
4. what to run before saying it is done, and to report the output, not "it works";
5. the owner's rules that apply: no merge, no deploy, no production, no secrets.

Use helpers only when the owner agreed to it, and no more than the parts are really separate.

## Putting it together
One hand joins the parts: merge one, run `verify.py`, merge the next. The whole is checked again as a
whole (`verify.py`, `e2e.py --rust`); parts that each passed can still fail together. What a helper
reports is a claim until you have seen it run.
