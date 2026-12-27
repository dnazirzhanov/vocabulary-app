# 0106 — Whoever sets a test sees each student's attempts, practice included

**Status:** Accepted (the owner's request, 27 December 2026). Replaces ADR 0046's rule that practice is private.

## Context
A teacher gave a class a spelling test. Both students finished 31 words, and the teacher saw no results. The attempts
were saved as «Тренировка»: until a test is opened, that is the only button a student has, and nothing said that it
wasn't the test. Practice was hidden from everyone, so the two students looked as if they had done nothing. A real test's
row gave only the score, never the words missed.

## Decision
- **The owner sees practice.** Under «Ещё не проходили», a student who has only practised has their latest result beneath
  their name, called «Тренировка». It never counts as a pass or a fail, on this page or on the group's.
- **A name opens that student's attempts:** tests and practices, newest first, with each missed word and what was written.
- **Only for whoever holds `manage_tests`.** The server decides; other members get neither the practice nor the attempts.
- **Students are told.** Their page says that practice is not the test, and that the owner sees its result.

## Consequences
- Practice done before this change becomes visible to the owner. The app had never told students that it was private.
- Practice is still removed after 35 days (ADR 0046); tests stay.
- The list shows the name, not a ranking (ADR 0053).
- The Rust server (ADR 0104) needs the same field and endpoint before it can replace this one.
