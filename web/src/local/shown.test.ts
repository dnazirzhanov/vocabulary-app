import { strict as assert } from 'node:assert';
import { beforeEach, test } from 'node:test';
import { ask, forgetShown, recall, remember, shownFor, warm } from './shown.ts';

beforeEach(forgetShown);

const later = <T>(value: T) => {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => (resolve = () => r(value)));
  return { promise, resolve: () => resolve(value) };
};

test('an answer is remembered, and shown at once next time', async () => {
  assert.equal(recall('groups'), undefined);
  assert.deepEqual(await ask('groups', async () => [1, 2]), [1, 2]);
  assert.deepEqual(recall('groups'), [1, 2]);
});

test('a tab opened while its warm-up is on the way waits for that answer, not a second one', async () => {
  let asked = 0;
  const slow = later(['a']);
  void warm('progress', () => ((asked += 1), slow.promise));
  const opened = ask('progress', () => ((asked += 1), Promise.resolve(['b'])));
  slow.resolve();
  assert.deepEqual(await opened, ['a']);
  assert.equal(asked, 1);
});

test('warming what is known asks nothing; asking again after a change asks afresh', async () => {
  remember('knowledge', 1);
  let asked = 0;
  await warm('knowledge', async () => ((asked += 1), 2));
  assert.equal(asked, 0);
  assert.equal(await ask('knowledge', async () => ((asked += 1), 3)), 3);
  assert.equal(recall('knowledge'), 3);
});

test('a failed warm-up is quiet, and the tab then asks for itself', async () => {
  const failing = warm('tasks', () => Promise.reject(new Error('offline')));
  const opened = ask('tasks', async () => 'fresh');
  await failing;
  assert.equal(await opened, 'fresh');
});

test("signing out forgets everything, and the last account's late answer is not kept", async () => {
  remember('groups', ['mine']);
  const slow = later(['theirs']);
  const asked = ask('library', () => slow.promise);
  forgetShown();
  assert.equal(recall('groups'), undefined);
  slow.resolve();
  await asked;
  assert.equal(recall('library'), undefined);
});

test('another sign-in forgets what the last one was shown; the same one keeps it', () => {
  shownFor('supabase|a');
  remember('groups', ['a']);
  shownFor('supabase|a');
  assert.deepEqual(recall('groups'), ['a']);
  shownFor(null);
  shownFor('supabase|b');
  assert.equal(recall('groups'), undefined);
});
