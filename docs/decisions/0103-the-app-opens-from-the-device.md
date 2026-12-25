# 0103. The app opens from the device, then asks the server

**Status:** accepted, 25 December 2026

## Context
The app felt slow to open, and a faster server alone couldn't mend it. One visit waited, one after
another, for the page (about 220 ms for a new connection), for the sign-in's hourly renewal, for
`/me` and `/decks`, then for the library. Until all had come the screen was empty, although the
device had kept every one of them for working offline (ADR 0060). The device's copy was used only
once the network had failed.

Worse: opened offline more than an hour after the last visit, the renewal failed and the learner saw
the sign-in form.

## Decision
- **Kept first.** The settings, the course and the decks are shown at once as last seen here; the
  server's answer takes their place. What the learner changed meanwhile isn't overwritten. Once
  something is shown, a server that fails takes nothing away.
- **The page too.** The service worker answers `/` and `/join/…` from its cache. A reload still goes
  to the server first. The page asks right away whether a newer build is out and, as before, reloads
  into it at the next change of tab (`lib/freshness.ts`).
- **Who is signed in** is read from the sign-in the device keeps. It is gone only when the learner
  signs out or the server refuses the renewal, not when the server can't be reached.

## Consequences
- After the first visit, opening the app takes no network at all.
- For a moment a screen may show yesterday's numbers.
- After a release, the first visit still opens the previous build. The API therefore has to keep
  working with the web app of the release before it (it already did, for tabs left open).
