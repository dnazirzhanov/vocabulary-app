# 0108. A link opens the deck or the test itself

Date: 27 December 2026. Status: accepted.

## Why
Students couldn't find the deck or the test their teacher meant: it took a tab, a group and a list to
get there. A group's decks and deadlines were folded away under «Управление группой». A deck could be
given to one group at a time. And «Все слова колоды» in spelling didn't work: it was hidden until a
first lesson, gave ten words by default (thirty at most), and started from the same ones each time.

## Decision
- **Links.** `/join/CODE/deck/ID` and `/join/CODE/test/ID`: the group's own invitation, plus what to
  open after it. A member lands on the deck or test with nothing to press; anyone else sees the
  invitation, joins, and lands there. Every member already sees the code, so the link gives away
  nothing new, and there is no new table, API or migration. If the code has been replaced since, the
  link still works for those in the group, and no longer invites others.
- **«Ссылка»** opens a phone's own sharing window, or copies. It is in the sharing window, on the
  deck's page (when one group has it), in the group's decks, and on the test's page for its owner.
- **«Колоды группы»** is a row on the group's page, for every member, naming the nearest deadline. It
  opens the list: nearest deadline first, a tap opens the deck.
- **«Поделиться с группой»** replaces «Дать группе», for texts and shadowing too. For decks, one or
  several groups are ticked and get it at once, with one optional deadline.
- **«Все слова»** is every word of the deck, offered before a first lesson too; no number to choose.
  The API still accepts `size` with it and ignores it, so older pages keep working.

## Consequences
- Whoever has the link can join the group, as with a plain invitation. «Новая ссылка» stops that.
- A big deck makes a long spelling; left halfway, it waits on the deck's page (ADR 0026).
- Only a group's owner can share a deck with it, as before (ADR 0040).
