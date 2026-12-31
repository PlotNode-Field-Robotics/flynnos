import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';
import { touchProblems } from './touch';

// Portal stage 5: the Review stack against a mocked /api/v1/review. The real
// routes are tested in Rust (crates/flynnos-portal-api/src/review_tests.rs);
// this checks what the page sends and how it behaves. All data is synthetic.

interface Card {
  id: string;
  kind: string;
  title: string;
  facts: { label: string; value: string }[];
  note: string | null;
  confidence: number | null;
  why: string | null;
  assessed_by: string | null;
  proposed_by: string;
  v: string;
  asked: boolean;
}

const card = (n: number, over: Partial<Card> = {}): Card => ({
  id: `AS-${n}`,
  kind: 'asset',
  title: `Synthetic device ${n}`,
  facts: [
    { label: 'Type', value: 'appliance' },
    { label: 'Make', value: 'Synthco' },
  ],
  note: null,
  confidence: 0.6,
  why: 'name matches, model unclear',
  assessed_by: 'desk-a',
  proposed_by: 'desk-a',
  v: `v:${n}`,
  asked: false,
  ...over,
});

interface Mock {
  cards: Card[];
  /** What the page sent to /review/act, in order. */
  acts: Record<string, string>[];
  /** Answer the next act with this (status, body) instead. */
  next: { status: number; body: unknown } | null;
  gets: number;
}

async function openReview(page: Page, cards: Card[]): Promise<Mock> {
  const m: Mock = { cards, acts: [], next: null, gets: 0 };
  await mockApi(page, newState({ signedIn: true }));
  await page.route('**/api/v1/review**', async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    const json = (status: number, body: unknown) =>
      route.fulfill({ status, contentType: 'application/json', headers: { 'cache-control': 'no-store' }, body: JSON.stringify(body) });
    if (req.method() === 'GET' && path === '/api/v1/review') {
      m.gets += 1;
      return json(200, { head: 5, total: m.cards.length, asked: m.cards.filter((c) => c.asked).length, items: m.cards });
    }
    if (req.method() === 'POST' && path === '/api/v1/review/act') {
      const b = JSON.parse(req.postData() || '{}') as Record<string, string>;
      m.acts.push(b);
      if (m.next) {
        const n = m.next;
        m.next = null;
        return json(n.status, n.body);
      }
      if (b.action === 'confirm' || b.action === 'reject') {
        m.cards = m.cards.filter((c) => c.id !== b.id);
        return json(200, { ok: true, action: b.action, id: b.id, receipt: `rc-${40 + m.acts.length}` });
      }
      if (b.action === 'ask') {
        const c = m.cards.find((x) => x.id === b.id);
        if (c) m.cards = [...m.cards.filter((x) => x.id !== b.id), { ...c, asked: true }];
        return json(200, { ok: true, action: 'ask', id: b.id });
      }
      if (b.action === 'undo') return json(200, { ok: true, action: 'undo' });
    }
    return json(404, { error: 'not_found' });
  });
  await page.goto('/review');
  await expect(page.getByRole('heading', { name: 'Review', level: 1 })).toBeVisible();
  // the heading is there before the stack: wait until the stack is read, or a
  // key or swipe can land while there is no card yet and decide nothing
  await expect(page.locator('[data-card]').or(page.getByRole('heading', { name: 'Nothing to review' }))).toBeVisible();
  return m;
}

const title = (page: Page) => page.locator('[data-card] h2');

test('nothing to review says so and shows no sample card', async ({ page }) => {
  await openReview(page, []);
  await expect(page.getByRole('heading', { name: 'Nothing to review' })).toBeVisible();
  await expect(page.locator('[data-card]')).toHaveCount(0);
  await expect(page.locator('[data-action="review.confirm"]')).toHaveCount(0);
});

test('a card shows what the server said, as plain text', async ({ page }) => {
  await openReview(page, [card(1, { title: '<b>bold</b> <img src=x onerror=alert(1)>', note: 'a <script>x</script> note' })]);
  await expect(title(page)).toHaveText('<b>bold</b> <img src=x onerror=alert(1)>');
  await expect(page.locator('[data-card] b, [data-card] img, [data-card] script')).toHaveCount(0);
  await expect(page.getByText('a <script>x</script> note')).toBeVisible();
  await expect(page.getByText('Assessed 60% sure by desk-a: name matches, model unclear')).toBeVisible();
  await expect(page.getByText('Not confirmed', { exact: true })).toBeVisible();
  await expect(page.getByText('1 not confirmed yet')).toBeVisible();
});

test('the buttons confirm and reject, send the version the card was read at, and move on', async ({ page }) => {
  const m = await openReview(page, [card(1), card(2), card(3)]);
  await page.locator('[data-action="review.confirm"]').click();
  await expect(title(page)).toHaveText('Synthetic device 2');
  await expect(page.getByRole('status')).toContainText('Confirmed AS-1');
  expect(m.acts[0]).toMatchObject({ id: 'AS-1', action: 'confirm', expected_version: 'v:1' });
  expect(m.acts[0]?.idempotency_key).toMatch(/^portal-rev-/);
  // no field can name a writer
  expect(Object.keys(m.acts[0] ?? {}).sort()).toEqual(['action', 'expected_version', 'id', 'idempotency_key']);

  await page.getByLabel(/Note, optional/).fill('a guest device');
  await page.locator('[data-action="review.reject"]').click();
  await expect(title(page)).toHaveText('Synthetic device 3');
  expect(m.acts[1]).toMatchObject({ id: 'AS-2', action: 'reject', expected_version: 'v:2', reason: 'a guest device' });
  // the note is used up
  await expect(page.getByLabel(/Note, optional/)).toHaveValue('');

  await page.locator('[data-action="review.reject"]').click();
  expect(m.acts[2]?.reason).toBeUndefined();
  await expect(page.getByRole('heading', { name: 'Nothing to review' })).toBeVisible();
});

test('ask sends the question and keeps the card, last in line, marked asked', async ({ page }) => {
  const m = await openReview(page, [card(1), card(2)]);
  await page.getByLabel(/Note, optional/).fill('Which model is it?');
  await page.locator('[data-action="review.ask"]').click();
  await expect(title(page)).toHaveText('Synthetic device 2');
  expect(m.acts[0]).toEqual(expect.objectContaining({ id: 'AS-1', action: 'ask', question: 'Which model is it?' }));
  expect(m.acts[0]).not.toHaveProperty('expected_version');
  await expect(page.getByText('2 not confirmed yet, 1 asked and waiting for an answer')).toBeVisible();
  // decide the other, and the asked one comes round, labelled
  await page.locator('[data-action="review.confirm"]').click();
  await expect(title(page)).toHaveText('Synthetic device 1');
  await expect(page.getByText('Asked, waiting for an answer').first()).toBeVisible();
});

test('undo puts the last confirm back using its receipt', async ({ page }) => {
  const m = await openReview(page, [card(1), card(2)]);
  await expect(page.locator('[data-action="review.undo"]')).toHaveCount(0);
  await page.locator('[data-action="review.confirm"]').click();
  await expect(title(page)).toHaveText('Synthetic device 2');
  // the mock keeps the confirmed card gone; undo brings it back on the reload
  m.cards = [card(1), card(2)];
  await page.locator('[data-action="review.undo"]').click();
  expect(m.acts[1]).toMatchObject({ action: 'undo', receipt: 'rc-41' });
  await expect(page.getByRole('status')).toContainText('Undone');
  await expect(title(page)).toHaveText('Synthetic device 1');
  // used once
  await expect(page.locator('[data-action="review.undo"]')).toHaveCount(0);
});

test('a swipe right confirms, left rejects, up asks', async ({ page }) => {
  const m = await openReview(page, [card(1), card(2), card(3), card(4)]);
  const swipe = async (dx: number, dy: number) => {
    const box = await page.locator('[data-card]').boundingBox();
    if (!box) throw new Error('no card');
    const x = box.x + box.width / 2;
    // start mid-card so an upward drag stays inside the viewport (a pointer
    // moved off the page is not delivered the same way in every browser)
    const y = box.y + box.height / 2;
    const ey = Math.max(y + dy, 8);
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + dx / 2, (y + ey) / 2, { steps: 4 });
    await page.mouse.move(x + dx, ey, { steps: 4 });
    await page.mouse.up();
  };
  await swipe(220, 10);
  await expect(page.getByRole('status')).toContainText('Confirmed AS-1');
  // the next card is in place (and the decision has landed) before the next swipe
  await expect(title(page)).toHaveText('Synthetic device 2');
  await swipe(-220, 10);
  await expect(page.getByRole('status')).toContainText('Rejected AS-2');
  await expect(title(page)).toHaveText('Synthetic device 3');
  await swipe(5, -220);
  await expect(page.getByRole('status')).toContainText('Asked about AS-3');
  expect(m.acts.map((a) => `${a.action} ${a.id}`)).toEqual(['confirm AS-1', 'reject AS-2', 'ask AS-3']);
});

test('a short drag springs back and decides nothing', async ({ page }) => {
  const m = await openReview(page, [card(1)]);
  const box = await page.locator('[data-card]').boundingBox();
  if (!box) throw new Error('no card');
  await page.mouse.move(box.x + box.width / 2, box.y + 40);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + 40, box.y + 44, { steps: 4 });
  await page.mouse.up();
  await expect(title(page)).toHaveText('Synthetic device 1');
  expect(m.acts).toEqual([]);
});

test('the arrow keys do the same as the swipes, and not while typing', async ({ page }) => {
  const m = await openReview(page, [card(1), card(2), card(3)]);
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('status')).toContainText('Confirmed AS-1');
  await expect(title(page)).toHaveText('Synthetic device 2');
  // typing in the note field is not a decision
  await page.getByLabel(/Note, optional/).focus();
  await page.keyboard.press('ArrowLeft');
  expect(m.acts.length).toBe(1);
  await page.getByLabel(/Note, optional/).blur();
  await page.keyboard.press('ArrowLeft');
  await expect(page.getByRole('status')).toContainText('Rejected AS-2');
  await expect(title(page)).toHaveText('Synthetic device 3');
  await page.keyboard.press('ArrowUp');
  await expect(page.getByRole('status')).toContainText('Asked about AS-3');
});

test('a conflict says it changed, did nothing, and shows the latest', async ({ page }) => {
  const m = await openReview(page, [card(1)]);
  m.cards = [card(1, { v: 'v:9', title: 'Synthetic device 1, newer' })];
  m.next = { status: 409, body: { error: 'conflict', message: 'it changed since you read it; nothing was written' } };
  const before = m.gets;
  await page.locator('[data-action="review.confirm"]').click();
  await expect(page.getByRole('alert')).toContainText('It changed since you looked, so nothing was done');
  await expect(title(page)).toHaveText('Synthetic device 1, newer');
  expect(m.gets).toBeGreaterThan(before);
});

test('a refused confirm says why in plain words and keeps the card', async ({ page }) => {
  const m = await openReview(page, [card(1)]);
  m.next = { status: 422, body: { error: 'not_permitted', problems: [{ code: 'not_permitted' }] } };
  await page.locator('[data-action="review.confirm"]').click();
  await expect(page.getByRole('alert')).toContainText('assessed at 90% or more');
  await expect(title(page)).toHaveText('Synthetic device 1');
  // still decidable another way
  await page.locator('[data-action="review.reject"]').click();
  await expect(page.getByRole('heading', { name: 'Nothing to review' })).toBeVisible();
  expect(m.acts.map((a) => a.action)).toEqual(['confirm', 'reject']);
});

test('every control of the screen is visible, 44px, named and uncovered', async ({ page }) => {
  await openReview(page, [card(1)]);
  expect(await touchProblems(page)).toEqual([]);
});

test("the card's id opens its record (FT-1677)", async ({ page }) => {
  await openReview(page, [card(1)]);
  const id = page.locator('[data-card]').getByRole('link', { name: 'AS-1' });
  await expect(id).toHaveAttribute('href', '/i/AS-1');
  await id.click();
  await expect(page).toHaveURL(/\/i\/AS-1$/);
});

test('codes on a card are plain words', async ({ page }) => {
  await openReview(page, [card(1, { facts: [{ label: 'Lifecycle', value: 'in_service' }], proposed_by: 'up' })]);
  await expect(page.locator('[data-card]')).toContainText('In service');
  await expect(page.locator('[data-card]')).toContainText('Proposed by the health check.');
  await expect(page.locator('[data-card]')).not.toContainText('in_service');
});
