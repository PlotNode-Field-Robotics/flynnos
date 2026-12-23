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
// Above the raw list: the status updates (FT-677), a timeline that pages and
// refreshes; the raw list sits under "Every change (raw)", closed at first.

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

/** Opens the page and, as these tests are about it, the raw section. */
async function open(page: Page, rows: Row[]) {
  const m: Mock = { rows, undos: [], next: null, lists: 0 };
  await mockApi(page, newState({ signedIn: true }));
  await mockChanges(page, m);
  await page.goto('/changes');
  await expect(page.getByRole('heading', { name: 'Recent changes', exact: true })).toBeVisible();
  await page.getByText('Every change (raw)').click();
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

// ---- status updates (FT-677) ----

interface Update {
  id: string;
  at_ms: number;
  who: { name: string; role: string | null };
  title: string;
  health: string | null;
  body: string;
  edited: { at_ms: number; by: string } | null;
  items: { id: string; kind: string; title: string | null }[];
}

const HOUR = 3_600_000;

/** `n` synthetic updates, newest first: SU-n an hour ago, SU-(n-1) two hours ago... */
const updates = (n: number): Update[] =>
  Array.from({ length: n }, (_, k) => ({
    id: `SU-${n - k}`,
    at_ms: NOW - (k + 1) * HOUR,
    who: { name: 'helper-a', role: 'agent' },
    title: `Synthetic update ${n - k}`,
    health: null,
    body: 'Done.',
    edited: null,
    items: [],
  }));

/** The route as the server answers it: `limit` and `before`, newest first. */
async function openLog(page: Page, log: Update[], over: Parameters<typeof newState>[0] = {}) {
  const m = { log, queries: [] as string[], fail: false, raw: 0 };
  await mockApi(page, newState({ signedIn: true, ...over }));
  await page.route('**/api/v1/changes**', (route) => {
    m.raw += 1;
    return route.fulfill({ json: { now_ms: NOW, window_s: 900, changes: rows() } });
  });
  await page.route('**/api/v1/status-updates**', (route) => {
    const q = new URL(route.request().url()).searchParams;
    m.queries.push(q.toString());
    if (m.fail) return route.fulfill({ status: 500, json: { error: 'internal' } });
    const num = (id: string) => Number(id.slice(3));
    const before = q.get('before');
    const rest = m.log.filter((u) => !before || num(u.id) < num(before));
    const part = rest.slice(0, Number(q.get('limit') ?? 10));
    const next = rest.length > part.length ? part[part.length - 1]!.id : null;
    return route.fulfill({ json: { now_ms: NOW, total: m.log.length, updates: part, next } });
  });
  await page.goto('/changes');
  await expect(page.getByRole('heading', { name: 'Status updates', exact: true })).toBeVisible();
  return m;
}

test('the status updates are a timeline: when, health, title, Markdown body, who and links', async ({ page }) => {
  const log = updates(2);
  Object.assign(log[0]!, {
    health: 'at_risk',
    body: 'The shed is **wired**.\n\n- Panel in\n- <img src=x onerror=alert(1)>',
    items: [{ id: 'FT-1', kind: 'task', title: 'Synthetic generator oil' }],
    edited: { at_ms: NOW, by: 'helper-b' },
  });
  await openLog(page, log);
  const all = page.getByTestId('status-update');
  await expect(all).toHaveCount(2);
  const first = all.first();
  await expect(first.locator('time')).toHaveAttribute('datetime', new Date(NOW - HOUR).toISOString());
  await expect(first).toContainText('1 hour ago');
  await expect(first.getByText('At risk')).toBeVisible();
  await expect(first.getByRole('heading', { name: 'Synthetic update 2' })).toBeVisible();
  await expect(first.locator('strong')).toHaveText('wired');
  // markup in the text stays text
  await expect(first.locator('img')).toHaveCount(0);
  await expect(first).toContainText('<img src=x');
  await expect(first).toContainText('helper-a, corrected');
  await expect(first.getByRole('link', { name: /FT-1/ })).toHaveAttribute('href', '/i/FT-1');
  await expect(all.nth(1).locator('.health')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Show older' })).toHaveCount(0);
  // nothing is wider than the screen
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
});

test('Show older pages through the log, and a refresh brings a new one without losing the older ones', async ({ page }) => {
  const m = await openLog(page, updates(23));
  const all = page.getByTestId('status-update');
  const more = page.getByRole('button', { name: 'Show older' });
  await expect(all).toHaveCount(10);
  await more.click();
  await expect(all).toHaveCount(20);
  expect(m.queries.at(-1)).toContain('before=SU-14');
  m.log = [{ ...updates(24)[0]!, title: 'Synthetic newest' }, ...m.log];
  await page.getByRole('button', { name: 'Refresh changes' }).click();
  await expect(all.first()).toContainText('Synthetic newest');
  await expect(all).toHaveCount(21);
  await more.click();
  await expect(all).toHaveCount(24);
  await expect(all.last()).toHaveAttribute('data-id', 'SU-1');
  await expect(more).toHaveCount(0);
  // a failed refresh says so and keeps what was read
  m.fail = true;
  await page.getByRole('button', { name: 'Refresh changes' }).click();
  await expect(page.getByText('The updates may be out of date')).toBeVisible();
  await expect(all).toHaveCount(24);
});

test('with none yet it says what they are for, and the raw list is closed and unread until opened', async ({ page }) => {
  const m = await openLog(page, []);
  await expect(page.getByText('No status updates yet')).toBeVisible();
  await expect(page.getByText('update status')).toBeVisible();
  await expect(page.getByTestId('change')).toHaveCount(0);
  expect(m.raw).toBe(0);
  await page.getByText('Every change (raw)').click();
  await expect(page.getByTestId('change')).toHaveCount(3);
  await expect(page.getByTestId('undo').first()).toBeVisible();
});

test('ids and addresses in a status update are links, and markup stays text (FT-1677)', async ({ page }) => {
  const log = updates(1);
  Object.assign(log[0]!, { body: 'Closed FT-2 under **F-058**: https://example.test/run <i>x</i> `FT-9`' });
  await openLog(page, log);
  const u = page.getByTestId('status-update');
  await expect(u.getByRole('link', { name: 'FT-2' })).toHaveAttribute('href', '/i/FT-2');
  await expect(u.getByRole('link', { name: 'F-058' })).toHaveAttribute('href', '/i/F-058');
  await expect(u.getByRole('link', { name: 'https://example.test/run' })).toHaveAttribute('href', 'https://example.test/run');
  // code and markup are left as they are
  await expect(u.getByRole('link', { name: 'FT-9' })).toHaveCount(0);
  await expect(u.locator('i')).toHaveCount(0);
});
