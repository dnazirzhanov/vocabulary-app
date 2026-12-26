import type { Page } from '@playwright/test';
import { expect, test } from './learner.ts';

/**
 * An answer that could not be assessed (ADR 0102): the page says whose fault it was, and one that
 * failed on our side is assessed again from the same recording. The API's answers are mocked; what
 * the server does with them is tested in backend/tests/test_speaking_recovery.py.
 */
test.use({ speaker: true, viewport: { width: 390, height: 844 } });

const SESSION = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa';
const assessment = {
  id: 'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb',
  transcript: 'It is green',
  transcript_words: [],
  pronunciation_score: 82,
  fluency_score: 61,
  vocabulary_score: 64,
  grammar_score: 80,
  coherence_score: 70,
  overall_score: 72,
  pronunciation_words: [],
  feedback_items: [],
  evidence: {},
  created_at: '2026-12-23T16:45:00Z',
};

/** Opens a failed answer from its question; `server` is what the API says of it from then on. */
async function openFailed(page: Page, canRetry: boolean) {
  const server = { status: 'failed', retries: 0, refuse: false };
  const summary = () => ({
    id: SESSION,
    question_id: 'spon-hometown',
    exercise_type: 'spontaneous',
    status: server.status,
    failure_reason: null,
    started_at: '2026-12-23T16:42:00Z',
    completed_at: null,
  });
  const detail = () => ({
    ...summary(),
    audio: null,
    assessment: server.status === 'done' ? assessment : null,
    can_retry: server.status === 'failed' && canRetry,
  });
  await page.route('**/api/speaking/sessions?question_id=*', (route) =>
    route.fulfill({ json: [{ ...summary(), overall_score: null }] }),
  );
  await page.route(`**/api/speaking/sessions/${SESSION}`, (route) => route.fulfill({ json: detail() }));
  await page.route(`**/api/speaking/sessions/${SESSION}/retry`, (route) => {
    server.retries += 1;
    if (server.refuse) return route.abort();
    server.status = 'uploaded';
    return route.fulfill({ json: detail() });
  });
  await page.goto('/');
  await page.getByRole('navigation').getByRole('button', { name: 'Речь' }).click();
  await page.getByRole('button', { name: /^Говорение/ }).click();
  await page.getByRole('button', { name: /Daily Life/ }).click();
  await page.getByRole('button', { name: /Describe your home city/ }).click();
  await page.getByRole('button', { name: /Ошибка/ }).click();
  await expect(page.getByRole('heading', { name: 'Оценка' })).toBeVisible();
  return server;
}

test('an answer that failed on our side is assessed again from the same recording', async ({ page }) => {
  const server = await openFailed(page, true);
  await expect(page.getByRole('alert')).toContainText('сбой на нашей стороне. Запись сохранена');

  // The request not getting through is said, and the button stays.
  server.refuse = true;
  await page.getByRole('button', { name: 'Оценить снова' }).click();
  await expect(page.getByText('Не получилось отправить. Попробуйте ещё раз.')).toBeVisible();

  server.refuse = false;
  await page.getByRole('button', { name: 'Оценить снова' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'Оцениваем вашу речь' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Оценить снова' })).toHaveCount(0);

  // The assessment arrives by itself.
  server.status = 'done';
  await expect(page.getByText('72%', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: /Грамматика/ })).toBeVisible();
  expect(server.retries).toBe(2);
});

test('a recording that could not be used: record again, no second assessment', async ({ page }) => {
  await openFailed(page, false);
  await expect(page.getByRole('alert')).toContainText('Запишите ответ ещё раз');
  await expect(page.getByRole('button', { name: 'Оценить снова' })).toHaveCount(0);
});
