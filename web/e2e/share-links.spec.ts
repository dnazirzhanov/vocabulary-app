import { type Browser, type BrowserContext, type Page } from '@playwright/test';
import { button, DEMO, expect, named, test } from './learner.ts';

// A link opens the deck or the test itself (ADR 0108), and the group lists its decks: nobody has to
// look for what the teacher means.

const WORDS = { неудача: 'setback', засуха: 'drought', урожай: 'harvest', фонарь: 'lantern', луг: 'meadow' };

async function newGroup(context: BrowserContext, name: string) {
  return (await (await context.request.post('/api/groups', { data: { name } })).json()) as {
    id: string;
    invite_code: string;
  };
}

async function newDeck(context: BrowserContext, title: string) {
  const deck = await (await context.request.post('/api/decks', { data: { title } })).json();
  for (const [translation, headword] of Object.entries(WORDS)) {
    const added = await context.request.post(`/api/decks/${deck.id}/words`, {
      data: { headword, translation, pos: 'noun', example: `An example with ${headword}.` },
    });
    expect(added.ok()).toBe(true);
  }
  return deck.id as string;
}

async function publish(context: BrowserContext, deckId: string, groupId: string, due_on: string | null = null) {
  const given = await context.request.post(`/api/decks/${deckId}/publish`, { data: { group_id: groupId, due_on } });
  expect(given.ok()).toBe(true);
}

async function student(browser: Browser, name: string) {
  const id = `e2e-s-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  const context = await browser.newContext({ extraHTTPHeaders: { ...DEMO, 'X-Dev-User': id } });
  await context.request.patch('/api/me', { data: { daily_target_words: 5, study_days_per_week: 6 } });
  return named(context, name);
}

/** What «Ссылка» puts on the clipboard. */
async function copied(page: Page, press: () => Promise<void>) {
  await press();
  await expect(page.getByRole('button', { name: 'Скопировано' }).first()).toBeVisible();
  return page.evaluate(() => navigator.clipboard.readText());
}

const heading = (page: Page, name: string) => page.getByRole('heading', { level: 1, name });
const inDays = (days: number) => new Date(Date.now() + days * 864e5).toISOString().slice(0, 10);

test.beforeEach(async ({ context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
});

test('a new deck is shared with several groups at once, and its link opens it', async ({ page, context, browser }) => {
  await named(context, 'Ольга');
  const first = await newGroup(context, '7Б');
  await newGroup(context, '8А');
  await newGroup(context, 'Кружок');
  await newDeck(context, 'Unit 4');

  await page.goto('/');
  await page.getByRole('button', { name: /^Unit 4/ }).click();
  await button(page, 'Поделиться с группой').click();
  const dialog = page.getByRole('dialog', { name: 'Поделиться с группой' });
  const share = dialog.getByRole('button', { name: 'Поделиться', exact: true });
  await expect(share).toBeDisabled(); // no group chosen
  await dialog.getByRole('checkbox', { name: '7Б' }).check();
  await dialog.getByRole('checkbox', { name: '8А' }).check();
  await dialog.getByLabel('Срок для выбранных групп').fill(inDays(7));
  await share.click();
  // Both have it, by the same day; the third is still there to choose.
  await expect(dialog.getByText(/^К \d+ /)).toHaveCount(2);
  await expect(dialog.getByRole('checkbox')).toHaveCount(1);

  const link = await copied(page, () =>
    dialog.getByRole('button', { name: 'Ссылка на колоду для группы «7Б»' }).click(),
  );
  expect(link).toContain(`/join/${first.invite_code}/deck/`);

  // Someone not in the group yet: joins it, then the deck itself, ready to study.
  const anna = await student(browser, 'Анна');
  const annaPage = await anna.newPage();
  await annaPage.goto(link);
  await expect(heading(annaPage, '7Б')).toBeVisible();
  await button(annaPage, 'Вступить').click();
  await expect(heading(annaPage, 'Unit 4')).toBeVisible();
  await expect(button(annaPage, 'Начать урок · 5 слов')).toBeEnabled();
  // A member: straight to the deck, nothing to press.
  await annaPage.goto(link);
  await expect(heading(annaPage, 'Unit 4')).toBeVisible();
  // «Назад» leads to where the deck lives.
  await button(annaPage, 'Колоды группы').click();
  await expect(heading(annaPage, 'Колоды группы')).toBeVisible();
  // The invitation was made anew: the old link still works for those already in.
  await context.request.post(`/api/groups/${first.id}/invite`);
  await annaPage.goto(link);
  await expect(heading(annaPage, 'Unit 4')).toBeVisible();
  await anna.close();
});

test('a test’s link opens the test', async ({ page, context, browser }) => {
  await named(context, 'Ольга');
  const group = await newGroup(context, '7Б');
  const deckId = await newDeck(context, 'Unit 4');
  await publish(context, deckId, group.id);
  const base = `/api/groups/${group.id}/tests/${deckId}`;
  await page.goto('/');
  await button(page, 'Друзья').click();
  await page.getByRole('button', { name: /^7Б/ }).click();
  await page.getByRole('button', { name: /^Тесты/ }).click();
  await page.getByRole('button', { name: /^Unit 4/ }).click();
  // Nothing to share before there is a test.
  await expect(button(page, 'Настроить тест')).toBeVisible();
  await expect(button(page, 'Ссылка на тест')).toHaveCount(0);
  await button(page, 'Настроить тест').click();
  await page.getByRole('dialog').getByRole('button', { name: 'Сохранить' }).click();
  await button(page, 'Открыть тест').click();
  const link = await copied(page, () => button(page, 'Ссылка на тест').click());
  expect(link).toContain(`/join/${group.invite_code}/test/${deckId}`);

  const anna = await student(browser, 'Анна');
  const annaPage = await anna.newPage();
  await annaPage.goto(link);
  await button(annaPage, 'Вступить').click();
  await expect(heading(annaPage, 'Unit 4')).toBeVisible();
  await expect(button(annaPage, 'Начать тест')).toBeVisible();
  // Only its owner shares it from here.
  await expect(button(annaPage, 'Ссылка на тест')).toHaveCount(0);
  expect((await anna.request.get(base)).ok()).toBe(true);
  await anna.close();
});

test('the group lists its decks with their deadlines, and a tap opens one', async ({ context, browser }) => {
  await named(context, 'Ольга');
  const group = await newGroup(context, '7Б');
  await publish(context, await newDeck(context, 'Без срока'), group.id);
  await publish(context, await newDeck(context, 'Позже'), group.id, inDays(9));
  await publish(context, await newDeck(context, 'Скоро'), group.id, inDays(2));

  const anna = await student(browser, 'Анна');
  await anna.request.post(`/api/groups/join/${group.invite_code}`);
  const annaPage = await anna.newPage();
  await annaPage.goto('/');
  await button(annaPage, 'Друзья').click();
  await annaPage.getByRole('button', { name: /^7Б/ }).click();
  // The group's page names the nearest one already.
  await expect(annaPage.getByRole('button', { name: /^Колоды группы · 3/ })).toContainText(/К \d+ .* · Скоро/);
  await annaPage.getByRole('button', { name: /^Колоды группы/ }).click();
  await expect(heading(annaPage, 'Колоды группы')).toBeVisible();
  // The nearest deadline first; no deadline last.
  const rows = annaPage.getByRole('main').getByRole('listitem');
  await expect(rows).toHaveText([/Скоро.*к \d+ /, /Позже.*к \d+ /, /Без срока.*без срока/]);
  await expect(annaPage.getByRole('button', { name: /^Убрать/ })).toHaveCount(0); // the owner's alone
  await annaPage.getByRole('button', { name: /^Скоро/ }).click();
  await expect(heading(annaPage, 'Скоро')).toBeVisible();
  await button(annaPage, 'Колоды группы').click();
  await expect(heading(annaPage, 'Колоды группы')).toBeVisible();
  await button(annaPage, 'К группе').click();
  await expect(heading(annaPage, '7Б')).toBeVisible();
  await anna.close();
});
