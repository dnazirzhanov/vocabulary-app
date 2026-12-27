# 0106 — No practice beside a group's test

**Status:** Accepted (the owner's decision, 27 December 2026). Replaces ADR 0046's «Тренировка» on a test's page.

## Context
A teacher's class finished a spelling test and no results showed. Every answer had been saved and handed in, but as
«Тренировка». Until a test is opened that was the only button a student had, and practice looks the same as the test
and is private, so the teacher saw two students who had done nothing.

## Decision
- **A test's page offers only the test.** Before it opens, a student reads «Тест ещё не открыт» and has nothing to press;
  once it opens, the one button is «Начать тест». Taking the choice away needs no explaining, so no text is added.
- **Spelling is practised on the deck's page** («Правописание»), where a group's deck already is for every member, with
  hints, «Трудные» and words not yet studied (ADR 0064).
- **Rejected:** showing practice results to the owner, with a note to students. It was built (#182), never deployed, and
  taken out: more on the screen for something that need not be there.

## Consequences
- Practices already finished stay in the student's own «Мои попытки», named as such, until the cleanup removes them
  after 35 days. An unfinished one can no longer be continued.
- The server still accepts practice, for copies of the app that still have the button: installed Android apps and pages
  not reloaded since. It can go once those are gone.
