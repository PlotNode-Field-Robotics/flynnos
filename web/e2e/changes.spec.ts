import type { Page, Route } from '@playwright/test';
import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// Recent changes and undo by change set (stage 5). The API is mocked with
// synthetic data: the real routes, TRON's undo and its window are tested in
// Rust (crates/flynnos-portal-api changes_tests.rs, crates/flynnosd
// portal_changes.rs). What is checked here: the page lists who, when, why and
// how many, offers Undo only where the server says so, shows the plain reason
// where it does not (too late, someone else's change), sends the receipt and
// the version it read, and on a conflict says so and reads the list again.
// This file has its own mock for /changes so the shared mock stays untouched.

interface Row {
  receipt: string;
  v: string;
  who: { name: string; role: string | null };
  at_ms: number;
  age_s: number;
  why: string | null;
  items: { count: number; sample: { id: string; title: string | null }[] };
  actions: string[];
  undoes: string[];
  undone_by: string | null;
  undo: Record<string, unknown>;
}

interface Mock {
  rows: Row[];
  /** Every undo body the page sent. */
  undos: Record<string, unknown>[];
  /** Answer the next undo with this (status, body) instead of success. */
  next: { status: number; body: unknown } | null;
  /** The list calls so far. */
  lists: number;
}

const NOW = 1_760_000_000_000;

function row(over: Partial<Row> & { receipt: string }): Row {
  return {
    v: `cv-${over.receipt}-a`,
    who: { name: 'flynn', role: 'human' },
    at_ms: NOW - 60_000,
    age_s: 60,
    why: 'Synthetic reason',
    items: { count: 1, sample: [{ id: 'FT-1', title: 'Synthetic generator oil' }] },
    actions: ['update'],
    undoes: [],
    undone_by: null,
    undo: { allowed: true, expires_in_s: 800 },
    ...over,
  };
}

async function mockChanges(page: Page, m: Mock) {
  const json = (route: Route, status: number, body: unknown) =>
    route.fulfill({
      status,
      contentType: 'application/json',
      headers: { 'cache-control': 'no-store' },
      body: JSON.stringify(body),
    });
  // registered after mockApi, so it answers first for these two paths
  await page.route('**/api/v1/changes**', async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (req.method() === 'GET' && path === '/api/v1/changes') {
      m.lists += 1;
      return json(route, 200, { now_ms: NOW, window_s: 900, changes: m.rows });
    }
    if (req.method() === 'POST' && path === '/api/v1/changes/undo') {
      const body = JSON.parse(req.postData() || '{}') as Record<string, unknown>;
      m.undos.push(body);
      if (m.next) {
        const n = m.next;
        m.next = null;
        return json(route, n.status, n.body);
      }
      // success: the row is undone, and the undo is a new row by the person
      const target = m.rows.find((r) => r.receipt === body.receipt);
      if (target) {
        target.undone_by = 'rc-99';
        target.undo = { allowed: false, code: 'already_undone', reason: 'Already undone by rc-99. Undo that one to put it back.' };
      }
      m.rows.unshift(
        row({ receipt: 'rc-99', why: 'Undone from Recent changes (Portal)', undoes: [String(body.receipt)], age_s: 0 }),
      );
      return json(route, 200, { ok: true, applied: 1 });
    }
    return json(route, 404, { error: 'not_found' });
  });
}

async function open(page: Page, rows: Row[]) {
  const m: Mock = { rows, undos: [], next: null, lists: 0 };
  await mockApi(page, newState({ signedIn: true }));
  await mockChanges(page, m);
  await page.goto('/changes');
  await expect(page.getByRole('heading', { name: 'Recent changes', exact: true })).toBeVisible();
  return m;
}

const rows = () => [
  row({ receipt: 'rc-5' }),
  row({
    receipt: 'rc-4',
    who: { name: 'helper-a', role: 'agent' },
    why: null,
    items: { count: 3, sample: [{ id: 'FT-2', title: 'Synthetic porch light' }, { id: 'FT-3', title: null }, { id: 'FT-4', title: 'Third' }] },
    actions: ['update', 'tag'],
    undo: {
      allowed: false,
      code: 'not_permitted',
      reason: 'rc-4 was written by helper-a (agent); only its writer or the owner may undo it',
    },
  }),
  row({
    receipt: 'rc-3',
    age_s: 1500,
    undo: {
      allowed: false,
      code: 'too_late',
      reason: 'Too late: undo works for 15 minutes after a change, and this one is 25 minutes old.',
    },
  }),
];

test('the list shows who, when, why and how many, and the reason when undo is not offered', async ({ page }) => {
  await open(page, rows());
  const list = page.getByTestId('change');
  await expect(list).toHaveCount(3);
  const mine = page.locator('[data-receipt="rc-5"]');
  await expect(mine).toContainText('You (Portal)');
  await expect(mine.getByTestId('why')).toHaveText('Synthetic reason');
  await expect(mine).toContainText('1 item: FT-1 Synthetic generator oil (update)');
  await expect(mine.getByTestId('undo')).toBeVisible();

  const agent = page.locator('[data-receipt="rc-4"]');
  await expect(agent).toContainText('helper-a');
  await expect(agent.getByTestId('why')).toHaveText('No reason was recorded.');
  await expect(agent).toContainText('3 items: FT-2 Synthetic porch light, FT-3, FT-4 Third (update, tag)');
  // no button, the plain reason instead: the page does not widen who may undo
  await expect(agent.getByTestId('undo')).toHaveCount(0);
  await expect(agent.getByTestId('cant')).toContainText('only its writer or the owner may undo it');

  const old = page.locator('[data-receipt="rc-3"]');
  await expect(old.getByTestId('undo')).toHaveCount(0);
  await expect(old.getByTestId('cant')).toContainText('Too late.');
  await expect(old.getByTestId('cant')).toContainText('25 minutes old');
});

test('Undo sends the receipt and the version it read, then lists the undo as a change', async ({ page }) => {
  const m = await open(page, rows());
  await page.locator('[data-receipt="rc-5"]').getByTestId('undo').click();
  await expect(page.getByTestId('note')).toContainText('Undone: rc-5');
  expect(m.undos).toHaveLength(1);
  expect(m.undos[0]).toMatchObject({ receipt: 'rc-5', v: 'cv-rc-5-a' });
  expect(String(m.undos[0]!.idempotency_key)).toMatch(/^undo-.{8,}/);
  // the page never names a writer or a reason of its own
  expect(Object.keys(m.undos[0]!).sort()).toEqual(['idempotency_key', 'receipt', 'v']);
  // the list was read again: rc-5 is undone, the undo is its own row (redo is offered)
  const undone = page.locator('[data-receipt="rc-5"]');
  await expect(undone).toContainText('Undone by rc-99');
  await expect(undone.getByTestId('undo')).toHaveCount(0);
  const redo = page.locator('[data-receipt="rc-99"]');
  await expect(redo).toContainText('Undid rc-5');
  await expect(redo.getByTestId('why')).toHaveText('Undone from Recent changes (Portal)');
  await expect(redo.getByTestId('undo')).toBeVisible();
});

test('a conflict says so in plain words and the list is read again', async ({ page }) => {
  const m = await open(page, rows());
  const before = m.lists;
  m.next = {
    status: 409,
    body: {
      error: 'changed_since_listed',
      message: 'That change has moved on since the list was loaded, so nothing was undone. The list has been refreshed.',
      refresh: true,
    },
  };
  // the row has moved on under the page: a new version on the next list
  m.rows[0]!.v = 'cv-rc-5-b';
  await page.locator('[data-receipt="rc-5"]').getByTestId('undo').click();
  await expect(page.getByTestId('problem')).toContainText('moved on since the list was loaded');
  await expect(page.getByTestId('note')).toHaveText('');
  await expect.poll(() => m.lists).toBeGreaterThan(before);
  // clicking again sends the new version
  await page.locator('[data-receipt="rc-5"]').getByTestId('undo').click();
  await expect(page.getByTestId('note')).toContainText('Undone: rc-5');
  expect(m.undos[1]).toMatchObject({ receipt: 'rc-5', v: 'cv-rc-5-b' });
});

test('a refusal from the server after the window is shown as it is, with no success note', async ({ page }) => {
  const m = await open(page, rows());
  m.next = {
    status: 409,
    body: {
      error: 'too_late',
      message: 'Too late: undo works for 15 minutes after a change, and this one is 16 minutes old.',
      refresh: true,
    },
  };
  await page.locator('[data-receipt="rc-5"]').getByTestId('undo').click();
  await expect(page.getByTestId('problem')).toContainText('Too late');
  await expect(page.getByTestId('note')).toHaveText('');
});

test('with nothing changed it says so, and All screens links to the page', async ({ page }) => {
  await open(page, []);
  await expect(page.getByText('No recent changes')).toBeVisible();
  await page.goto('/more');
  await page.getByRole('button', { name: /Recent changes/ }).click();
  await expect(page).toHaveURL(/\/changes$/);
  await expect(page.getByRole('heading', { name: 'Recent changes', exact: true })).toBeVisible();
});
