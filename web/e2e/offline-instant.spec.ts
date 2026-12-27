import { type Page } from '@playwright/test';
import { expect, test } from './learner.ts';

// Opening the app doesn't wait for the network (ADR 0103): the page, the settings and the decks come
// from this device at once, and the server's take their place when they arrive.

const home = (page: Page) => page.getByRole('heading', { level: 1, name: 'Мои колоды' });

async function visit(page: Page) {
  await page.goto('/');
  await expect(home(page)).toBeVisible();
  await page.evaluate(() => navigator.serviceWorker.ready);
  await page.waitForLoadState('networkidle');
}

test('the second visit shows my decks before the server answers, then what is new', async ({ page, context }) => {
  await context.request.post('/api/decks', { data: { title: 'Путешествия' } });
  await visit(page);
  await context.request.post('/api/decks', { data: { title: 'Кухня' } });

  let answer = () => {};
  const held = new Promise<void>((resolve) => (answer = resolve));
  await page.route('**/api/**', async (route) => {
    await held;
    await route.fallback();
  });
  await page.goto('about:blank');
  await page.goto('/');
  await expect(page.getByRole('button', { name: /^Путешествия/ })).toBeVisible();
  await expect(page.getByRole('button', { name: /^Кухня/ })).toHaveCount(0);

  answer();
  await expect(page.getByRole('button', { name: /^Кухня/ })).toBeVisible();
});

test('the page itself comes from this device, not over the network', async ({ page }) => {
  await visit(page);
  await page.goto('about:blank');
  await page.goto('/');
  await expect(home(page)).toBeVisible();
  // (Without routes: while there are any, Playwright turns the cache off, as a reload does.)
  const travelled = await page.evaluate(
    () => (performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming).transferSize,
  );
  expect(travelled).toBe(0);
});

test('a server that fails takes nothing away', async ({ page, context }) => {
  await context.request.post('/api/decks', { data: { title: 'Путешествия' } });
  await visit(page);
  await page.route('**/api/**', (route) => route.fulfill({ status: 500, json: {} }));
  const failed = page.waitForResponse('**/api/decks/library');
  await page.goto('/');
  await failed;
  await expect(page.getByRole('button', { name: /^Путешествия/ })).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);
});
