import assert from 'node:assert/strict';
import test from 'node:test';
import { groupLink, parseInvite } from './shareLink.ts';

const course = { kind: 'deck', deckId: 'a1-a2' } as const;
const own = { kind: 'test', deckId: 'g-0b6f4c1e-2a57-4f0e-9d7b-1f2f9f3a1c11' } as const;

test('a link made for a deck or a test is read back as the same', () => {
  for (const target of [course, own]) {
    assert.deepEqual(parseInvite(groupLink('ABCD2345', target)), { code: 'ABCD2345', target });
  }
  assert.deepEqual(parseInvite(groupLink('ABCD2345', own) + '/'), { code: 'ABCD2345', target: own });
});

test('a plain invitation still is one', () => {
  assert.deepEqual(parseInvite('/join/ABCD-2345'), { code: 'ABCD-2345' });
});

test('anything else is no invitation', () => {
  for (const path of [
    '/',
    '/join/',
    '/join/AB',
    '/join/ABCD2345/deck',
    '/join/ABCD2345/other/x',
    '/join/ABCD2345/deck/a/b',
  ]) {
    assert.equal(parseInvite(path), null, path);
  }
});
