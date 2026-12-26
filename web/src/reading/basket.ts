import { addCard, createDeck, deckCards, LocalError, myDecks, removeCard } from '../local/myDecks.ts';
import type { AccountDb, LocalCard } from '../local/db.ts';
import { HEADING, isOwn, type Article, type Meaning } from './articles.ts';
import { firstUse } from './text.ts';

/**
 * An article's basket is a deck of the learner's own (docs/experiments/reading-mode/decisions.md §2):
 * made on the first «Добавить», named after the article; each saved word is a card at once, synced
 * and scheduled like any other.
 */

const mapKey = (account: string) => `reading-decks:${account}`;

function readMap(account: string): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(mapKey(account)) ?? '{}') as Record<string, string>;
  } catch {
    return {};
  }
}

function remember(account: string, articleId: string, deckId: string) {
  try {
    localStorage.setItem(mapKey(account), JSON.stringify({ ...readMap(account), [articleId]: deckId }));
  } catch {
    // private mode: found again by its title next time
  }
}

/** How a deck names the reading it was made from (`decks.reading_ref` on the server). */
export const readingRef = (articleId: string) => (isOwn(articleId) ? `reading:${articleId}` : `library:${articleId}`);

/**
 * The article's deck if it exists: by the reading it was made from; a deck made before decks
 * said so, by the id kept here, else (another device) by its title.
 */
export async function findDeck(db: AccountDb, account: string, articleId: string, title: string) {
  const decks = await myDecks(db);
  const kept = readMap(account)[articleId];
  const deck =
    decks.find((one) => one.readingRef === readingRef(articleId)) ??
    decks.find((one) => one.id === kept) ??
    decks.find((one) => !one.readingRef && one.title === deckTitle(title));
  if (deck) remember(account, articleId, deck.id);
  return deck?.id ?? null;
}

/** Deck titles are at most 80 characters (`Title` in backend/app/schemas/decks.py). */
export const deckTitle = (title: string) => (title.length <= 80 ? title : `${title.slice(0, 79).trimEnd()}…`);

export async function basketCards(db: AccountDb, deckId: string | null): Promise<LocalCard[]> {
  return deckId ? deckCards(db, deckId) : [];
}

/** The card already saved for this word (by its dictionary form), if any. */
export const cardFor = (cards: readonly LocalCard[], lemma: string) =>
  cards.find((card) => card.headword.toLowerCase() === lemma.toLowerCase()) ?? null;

export async function addWord(
  db: AccountDb,
  account: string,
  article: { id: string; title: string; language: string },
  meaning: Meaning,
  sentence: string,
): Promise<string> {
  const deckId =
    (await findDeck(db, account, article.id, article.title)) ??
    (await createDeck(db, deckTitle(article.title), article.language, new Date(), readingRef(article.id))).id;
  remember(account, article.id, deckId);
  await addCard(db, deckId, {
    headword: meaning.l,
    pos: meaning.p ?? 'other',
    translation: meaning.t.length <= 120 ? meaning.t : meaning.t.slice(0, 120),
    example: sentence,
    example_translation: '',
    language: article.language,
  });
  return deckId;
}

/** Several of the text's words at once, by dictionary form; one that can't be a card is passed over. */
export async function addWords(db: AccountDb, account: string, article: Article, words: readonly string[]) {
  const body = article.body.map((paragraph) => paragraph.replace(HEADING, ''));
  const have = new Set(
    (await basketCards(db, await findDeck(db, account, article.id, article.title))).map((card) =>
      card.headword.toLowerCase(),
    ),
  );
  let added = 0;
  for (const word of words) {
    const use = have.has(word) ? null : firstUse(body, article.glossary, word);
    if (!use) continue;
    try {
      await addWord(db, account, article, use.meaning, use.sentence);
      added += 1;
    } catch (error) {
      if (!(error instanceof LocalError && ['word_in_deck', 'invalid_request'].includes(error.code))) throw error;
    }
  }
  return added;
}

export const removeWord = (db: AccountDb, cardId: string) => removeCard(db, cardId);
