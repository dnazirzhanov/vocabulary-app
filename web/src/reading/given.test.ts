import assert from 'node:assert/strict';
import { test } from 'node:test';
import { placeGiven } from './given.ts';

const TOPICS = ['science', 'history'];
const one = (id: string, place: { mine?: boolean; topic?: string | null; category?: string | null } = {}) => ({
  id,
  mine: false,
  ...place,
});
const ids = (list?: { id: string }[]) => list?.map((item) => item.id);

test('a given reading is where its owner filed it', () => {
  const placed = placeGiven(
    [one('a', { topic: 'history' }), one('b', { category: 'Уроки' }), one('c', { category: 'уроки ' }), one('d')],
    TOPICS,
  );
  assert.deepEqual(ids(placed.byTopic.get('history')), ['a']);
  // Two people's categories of one name are one section, named as the first wrote it.
  assert.deepEqual([...placed.byCategory.keys()], ['уроки']);
  assert.equal(placed.byCategory.get('уроки')?.name, 'Уроки');
  assert.deepEqual(ids(placed.byCategory.get('уроки')?.given), ['b', 'c']);
  assert.deepEqual(ids(placed.unfiled), ['d']);
});

test('what I gave, a topic this app does not know, and an older answer stay under «От групп»', () => {
  const placed = placeGiven(
    [one('mine', { mine: true, topic: 'history' }), one('new', { topic: 'music' }), { id: 'old', mine: false }],
    TOPICS,
  );
  assert.deepEqual(ids(placed.unfiled), ['mine', 'new', 'old']);
  assert.equal(placed.byTopic.size + placed.byCategory.size, 0);
});
