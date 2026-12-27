import { type Page } from '@playwright/test';
import { expect, test } from './learner.ts';

// Every tab opens in its first frame (ADR 0107): its code and data are fetched once the app has
// opened, and a tab seen before shows what it showed, while the server is asked again behind it.

const SLOW_MS = 1500;
// Well under the server's delay: a tab that waited for the network couldn't pass.
const AT_ONCE = { timeout: 500 };

/** The app opened, and its quiet-time warm-up of every tab done. */
async function opened(page: Page, ...warmed: string[]) {
  const answered = warmed.map((path) => page.waitForResponse((r) => new URL(r.url()).pathname === path));
  await page.goto('/');
  await expect(page.getByRole('heading', { level: 1, name: 'Мои колоды' })).toBeVisible();
  await Promise.all(answered);
  await page.waitForLoadState('networkidle');
}

/** From now on the server takes its time, as a phone far away on a bad connection. */
const slowServer = (page: Page) =>
  page.route('**/api/**', async (route) => {
    await new Promise((resolve) => setTimeout(resolve, SLOW_MS));
    await route.fallback();
  });

async function open(page: Page, tab: string) {
  await page.getByRole('navigation').getByRole('button', { name: tab, exact: true }).click();
  await expect(page.getByText('Загружаем…')).toHaveCount(0);
}

test.describe('a reader', () => {
  test.use({ reader: true });

  test('opens every tab at once, the first time too, with a slow server', async ({ page, context }) => {
    await context.request.post('/api/groups', { data: { name: 'Вечерний класс' } });
    await context.request.post('/api/tasks', {
      data: { title: 'Позвонить репетитору', due_on: new Date().toLocaleDateString('sv') },
    });
    await opened(page, '/api/groups', '/api/progress/decks', '/api/tasks', '/api/readings');
    await slowServer(page);

    await open(page, 'Планы');
    await expect(page.getByText('Позвонить репетитору')).toBeVisible(AT_ONCE);
    await open(page, 'Друзья');
    await expect(page.getByText('Вечерний класс')).toBeVisible(AT_ONCE);
    await open(page, 'Прогресс');
    await expect(page.getByRole('heading', { level: 1, name: 'Прогресс' })).toBeVisible(AT_ONCE);
    await open(page, 'Чтение');
    await expect(page.getByRole('heading', { level: 1, name: 'Чтение' })).toBeVisible(AT_ONCE);
    await open(page, 'Речь');
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible(AT_ONCE);
    await open(page, 'Сегодня');
    await expect(page.getByRole('heading', { level: 1, name: 'Мои колоды' })).toBeVisible(AT_ONCE);
  });

  test('a tab opened again shows what it showed at once, then what changed meanwhile', async ({ page, context }) => {
    await context.request.post('/api/groups', { data: { name: 'Вечерний класс' } });
    await opened(page, '/api/groups');
    await open(page, 'Друзья');
    await expect(page.getByText('Вечерний класс')).toBeVisible();
    await open(page, 'Сегодня');

    await context.request.post('/api/groups', { data: { name: 'Утренний класс' } });
    await slowServer(page);
    await open(page, 'Друзья');
    await expect(page.getByText('Вечерний класс')).toBeVisible(AT_ONCE);
    await expect(page.getByText('Утренний класс')).toHaveCount(0);
    // The server's answer, a moment later, takes its place.
    await expect(page.getByText('Утренний класс')).toBeVisible({ timeout: SLOW_MS + 5000 });
  });
});

test('a learner without «Чтение» never fetches any of it', async ({ page }) => {
  const requests: string[] = [];
  page.on('request', (request) => requests.push(request.url()));
  await opened(page, '/api/groups');
  expect(requests.filter((url) => /\/reading\/|literata|ReadingScreens|\/api\/readings/i.test(url))).toEqual([]);
});

test.describe('a writer', () => {
  test.use({ writer: true });

  test('opens «Письмо» at once, the first time too', async ({ page }) => {
    await opened(page, '/api/writing/topics');
    await slowServer(page);
    await open(page, 'Письмо');
    await expect(page.getByRole('heading', { level: 1, name: 'Письмо' })).toBeVisible(AT_ONCE);
  });
});
