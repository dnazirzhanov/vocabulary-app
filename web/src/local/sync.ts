import { useEffect, useState } from 'react';
import { api, ApiError } from '../lib/api.ts';
import type { AccountDb, OutboxOp } from './db.ts';
import { keepAudioAhead, refreshPack, takePackWanted } from '../study/device.ts';
import { ANSWERS_PER_PUSH, nextBatch } from './batch.ts';
import { applyPull, applyResults, syncState } from './myDecks.ts';

export { ANSWERS_PER_PUSH };
import { localDb } from './session.ts';

/**
 * Sends this device's changes (decks, settings, answers) and brings the server's (ADR 0061,
 * 0062): my decks, then the study pack. Runs when the app opens, when
 * the connection comes back, when the app is looked at again, and a moment after each change.
 * One tab at a time (a browser lock); the server applies each change once anyway. A change the
 * server can't be reached for stays, and is sent next time: nothing is dropped for want of a
 * connection or an expired sign-in.
 */

let running: Promise<void> | null = null;
let again = false;
let timer: ReturnType<typeof setTimeout> | undefined;
const listeners = new Set<() => void>();

/** Something on this device changed (a local edit, or the server's answer): screens redraw. */
export function localChanged() {
  for (const listener of listeners) listener();
}

let edits = 0;

/**
 * How many edits have been made to the decks here since the page opened. A screen's copy read
 * before an edit is out of date: a deck deleted a moment ago must not be shown again (ADR 0107).
 * The server's answers don't count: what they bring is shown a moment later anyway.
 */
export const localEdits = () => edits;

/** A number that changes whenever this device's decks do, to reload from the store. */
export function useLocalVersion(): number {
  const [version, setVersion] = useState(0);
  useEffect(() => {
    const listener = () => setVersion((value) => value + 1);
    listeners.add(listener);
    return () => void listeners.delete(listener);
  }, []);
  return version;
}

/** After a local change: soon, so several quick ones go together. */
export function syncSoon(delay = 1000) {
  edits += 1;
  localChanged();
  clearTimeout(timer);
  timer = setTimeout(() => void syncNow(), delay);
}

export function syncNow(): Promise<void> {
  const db = localDb();
  if (!db) return Promise.resolve();
  if (running) {
    again = true;
    return running;
  }
  const work = () => cycle(db);
  running = (navigator.locks ? navigator.locks.request(`sync-${db.name}`, work) : work())
    .catch(() => undefined)
    .finally(() => {
      running = null;
      localChanged();
      if (again) {
        again = false;
        void syncNow();
      }
    });
  return running;
}

const wire = (item: OutboxOp) => ({ op_id: item.opId, kind: item.kind, ...item.payload });

/** Brings my decks up to date; true when any of them changed (the study pack then follows). */
async function pullFrom(db: AccountDb, fromScratch = false): Promise<boolean> {
  const state = await syncState(db);
  const cursor = fromScratch ? 0 : state.cursor;
  const pulled = await api.syncPull(cursor, fromScratch ? null : state.pulledAt);
  await applyPull(db, pulled);
  return pulled.full || pulled.decks.length > 0 || pulled.deleted_decks.length > 0;
}

async function mark(db: AccountDb, batch: OutboxOp[], status: OutboxOp['status'], error?: string) {
  const tx = db.transaction('outbox', 'readwrite');
  for (const item of batch) {
    const current = await tx.store.get(item.seq!);
    if (!current) continue;
    await tx.store.put({
      ...current,
      status,
      attempts: current.attempts + (error ? 1 : 0),
      ...(error ? { lastError: error } : {}),
    });
  }
  await tx.done;
}

async function cycle(db: AccountDb) {
  // First time on this device: everything of mine, before sending anything against it.
  if (!(await syncState(db)).pulledAt) await pullFrom(db, true);
  // Anything sent but answers (a lesson's end, cards, decks, settings) changes what the study pack
  // holds; so does a deck changed elsewhere: then it is fetched again at once.
  let changed = false;
  for (;;) {
    // In order made; one left "sending" by a closed app is simply sent again.
    const batch = nextBatch(await db.getAll('outbox'));
    if (batch.length === 0) break;
    await mark(db, batch, 'sending');
    let results;
    try {
      results = (await api.syncPush(batch.map(wire), (await syncState(db)).pulledAt)).results;
    } catch (error) {
      await mark(db, batch, 'pending', error instanceof Error ? error.message : 'error');
      // Away longer than deletions are remembered: everything again, then the changes.
      if (error instanceof ApiError && error.code === 'resync_required') {
        await pullFrom(db, true);
        continue;
      }
      throw error; // no connection, signed out: they wait for next time
    }
    await applyResults(db, batch, results);
    changed ||= batch.some((item) => item.kind !== 'study.answer');
  }
  changed = (await pullFrom(db)) || changed;
  // With every change of this device in, the study pack holds them all (ADR 0062); it is also
  // this device's contact with the server. Then the week's recordings, quietly.
  await refreshPack(db, changed || takePackWanted());
  void keepAudioAhead(db).catch(() => 0);
}

if (typeof window !== 'undefined') {
  window.addEventListener('online', () => void syncNow());
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') void syncNow();
  });
}
