/**
 * What each tab last showed, kept while the page is open (ADR 0107). A tab opened again shows it in
 * its first frame, with no «Загрузка», and the server's answer replaces it a moment later. A tab
 * opened for the first time finds it ready too: `warm` asks for every tab's data once the app has
 * opened. Only the signed-in account's: emptied when it signs out or another signs in.
 *
 * Nothing here is written to the device; what works offline is still only what `withSnapshot`
 * keeps (session.ts).
 */
const kept = new Map<string, unknown>();
// Asked by `warm` and not answered yet: a tab opened meanwhile waits for that answer, not a second.
const warming = new Map<string, Promise<unknown>>();
// Bumped on sign-out: an answer for the account before arrives too late to be kept.
let generation = 0;

/** What the tab showed last, if it has been shown (or warmed) since the app opened. */
export function recall<T>(key: string): T | undefined {
  return kept.get(key) as T | undefined;
}

/** Keeps what a tab now shows; returns it, to be used in a `.then`. */
export function remember<T>(key: string, value: T): T {
  kept.set(key, value);
  return value;
}

/**
 * The server's answer for a tab, remembered. Joins the warm-up's request when one is still on its
 * way; otherwise asks afresh, so a reload after a change never gets an answer from before it.
 */
export function ask<T>(key: string, fetch: () => Promise<T>): Promise<T> {
  const asked = warming.get(key) as Promise<T> | undefined;
  // The warm-up failed (no connection a moment ago): this tab asks for itself.
  if (asked) return asked.catch(() => fetch());
  const at = generation;
  return fetch().then((value) => (at === generation ? remember(key, value) : value));
}

/** Asks for a tab's data ahead of its opening; nothing if it is known or already on its way. */
export function warm<T>(key: string, fetch: () => Promise<T>): Promise<void> {
  if (kept.has(key)) return Promise.resolve();
  const before = warming.get(key);
  if (before) return before.then(noop, noop);
  const at = generation;
  const entry: Promise<T> = fetch()
    .then((value) => (at === generation ? remember(key, value) : value))
    .finally(() => {
      if (warming.get(key) === entry) warming.delete(key);
    });
  warming.set(key, entry);
  // The tab asks again when it opens, and says then what went wrong.
  return entry.then(noop, noop);
}

const noop = () => undefined;

/** Signing out, or another account signing in: nothing of the last one is shown or kept. */
export function forgetShown() {
  generation += 1;
  kept.clear();
  warming.clear();
}

let owner: string | null = null;

/**
 * Who is signed in now (null: no one), told before any tab is drawn. Another sign-in than the last
 * one forgets what it showed, however the last one ended (signed out here, or refused by the server).
 */
export function shownFor(subject: string | null) {
  if (subject === owner) return;
  forgetShown();
  owner = subject;
}
