# 0105 — A text's words are chosen on the text; a given text keeps its section

**Status:** Accepted (the owner, 26 December 2026: «i should be able to press a button and then create new words
out of that text»; «the words of the text must be clickable»; «when I add a text under a section, it's always
under the group section for others»). 0102–0104 belong to branches not merged yet.

## Decision
- **«Подобрать слова»** under the title of one's own text:
  - The model only *chooses* among the text's dictionary forms (`POST /readings/{id}/words`). Their meanings are
    already written with the text, so the answer is short and quick, and nothing it invents can become a card.
  - About one word for every fifteen in the text, 5 to 20 at a time.
  - The words become cards of the text's own deck at once, through the outbox, as a tapped word does.
  - Pressed before the meanings are ready, it waits for them.
- **The text is the editor.** After picking, or with «Изменить слова», a tap on any word adds it or takes it away:
  - Words in the set have a tint and a line under them, wherever they occur.
  - One bar of a fixed height says the word, its meaning and what happened. No sheet covers the text and nothing
    in it moves.
  - «Готово» returns to reading, where a tap opens the meaning as before.
  - «Подобрать ещё» never brings back a word just taken away.
- **A given text is where its owner filed it.** `AssignmentOut` has the text's `topic` or its category's name, as
  they are now.
  - The group's members see the text in that topic, or in a category of that name (merged with their own).
  - «От групп» keeps texts filed nowhere, library articles, and what one gave oneself: the way to the group's
    answers.

## Consequences
- The name of a category becomes visible to the groups its texts are given to.
- One small model call for each press, counted in the daily limit of drafts.
- Changing the set after giving the text does not change the deck the group already has.
- The Rust server (0104) needs both API changes before it replaces this one.
