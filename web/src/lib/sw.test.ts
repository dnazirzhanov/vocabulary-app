import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

// The service worker's answer to opening the app (public/sw.js, ADR 0103), run with a stand-in for
// the browser: which of the kept page and the server's is given.

type Navigation = { url: string; cache?: string; isReloadNavigation?: boolean };

function open({ url, cache = 'default', isReloadNavigation = false }: Navigation, kept: boolean, online: boolean) {
  const listeners: Record<string, (event: object) => void> = {};
  const self = {
    location: { origin: 'https://app.test' },
    addEventListener: (name: string, listener: (event: object) => void) => (listeners[name] = listener),
  };
  vm.runInNewContext(readFileSync(new URL('../../public/sw.js', import.meta.url), 'utf8'), {
    self,
    URL,
    Response,
    caches: { match: async () => (kept ? 'kept' : undefined) },
    fetch: async () => {
      if (!online) throw new TypeError('no connection');
      return 'server';
    },
  });
  let answer: Promise<string> | null = null;
  listeners.fetch({
    request: { method: 'GET', mode: 'navigate', url: `https://app.test${url}`, cache, isReloadNavigation },
    respondWith: (given: Promise<string>) => (answer = given),
  });
  assert.ok(answer);
  return answer as Promise<string>;
}

test('the app opens from the device, not waiting for the server', async () => {
  assert.equal(await open({ url: '/' }, true, true), 'kept');
  assert.equal(await open({ url: '/join/ABCD-1234' }, true, true), 'kept');
});

test('a reload asks the server, so a newer build can load', async () => {
  assert.equal(await open({ url: '/', isReloadNavigation: true }, true, true), 'server');
  assert.equal(await open({ url: '/', cache: 'no-cache' }, true, true), 'server');
});

test('without a connection a reload opens the kept app too', async () => {
  assert.equal(await open({ url: '/', cache: 'no-cache' }, true, false), 'kept');
});

test('nothing kept yet, or not a page of the app: the server', async () => {
  assert.equal(await open({ url: '/' }, false, true), 'server');
  assert.equal(await open({ url: '/icons/icon-192.png' }, true, true), 'server');
});
