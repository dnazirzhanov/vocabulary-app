# 0107. Every tab opens at once

**Status:** accepted, 25 December 2026

## Context
Opening a tab showed «Загружаем…» first. The owner's bar is that a tab must be on screen in well
under half a second. Measured on the owner's own data:
- **Планы and Письмо, first time: about 330 ms**, although their code arrived in 4–7 ms. React 19
  holds back a screen whose code it waited for by about 300 ms before showing it.
- **Друзья, Прогресс and Сегодня, every time:** a loading screen while the server was asked again,
  because each tab forgot its data when it was left.

On the live site each of these requests also crosses about 0.2 s of distance, so the wait grows to
0.3–1 s. Making the server faster can't remove that.

## Decision
- **A tab opened again shows what it showed last,** in its first frame, and asks the server behind it
  (`local/shown.ts`). When the answer comes, it replaces what was shown.
- **Even the first time.** Once the app has opened and is quiet, each tab's code is loaded and its data
  asked for (`warmTabs` in `App.tsx`; each tab's `warm…`). Only the tabs this learner has, data only
  online. A tab opened while that is still on its way waits for the same request, not a second one.
- **Code loaded ahead is drawn at once** (`nav/preloadable.tsx`). `lazy` alone would still wait and
  hold the screen back.
- **Never another account's data.** It is kept in memory only, never on the device, and is forgotten
  as soon as another sign-in is seen. That happens before any tab is drawn, however the last session
  ended.
- **Never a deck deleted a moment ago.** A copy of what depends on this device's decks (home's list,
  «Учёба на сегодня») isn't used once a deck has been edited here since it was read. «Планы» then
  builds the list from the device's own copies, in milliseconds, while the server is asked.
- **Changes made on a tab** (a tick, a deleted exercise) are kept with it, so coming back never shows
  the state before them.

What works offline is unchanged: only what `withSnapshot` keeps on the device (ADR 0060).

## Consequences
- Measured with a server made 300 ms slower than this computer's, on a device opened for the first
  time: every tab is complete in 7–33 ms, with nothing changing after.
- For a moment a tab may show what it showed a minute ago, as home already does (ADR 0103).
- Once the app has opened, it asks for about ten more things in the background (one more for each
  shadowing exercise, for its tick).
- A tab tapped before that has come still waits for the server, as before.
