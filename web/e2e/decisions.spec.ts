import { expect, openMenu, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';
import type { Page, Route } from '@playwright/test';

// The decision register (stage 6): a read-only list and detail. The API is
// mocked with synthetic data; the real routes, the sensitive-field drop and
// the person exclusion are tested in Rust (crates/flynnos-portal-api,
// crates/flynnosd). What is checked here: his words and Claude's reading are
// separate blocks with their labels, a superseded decision is greyed and
// linked to what replaced it, a suggestion is never called a decision, the
// text is shown as text, every control is 44 px, and nothing is written.

interface Row {
  id: string;
  kind: 'decision' | 'legacy';
  title: string;
  status: string;
  date: string | null;
  superseded: boolean;
  superseded_by: { id: string; title: string }[];
  supersedes: { id: string; title: string }[];
}

const ROWS: Row[] = [
  {
    id: 'F-2',
    kind: 'decision',
    title: 'Synthetic new choice',
    status: 'decided',
    date: '2026-03-09',
    superseded: false,
    superseded_by: [],
    supersedes: [{ id: 'F-1', title: 'Synthetic old choice' }],
  },
  {
    id: 'F-1',
    kind: 'decision',
    title: 'Synthetic old choice',
    status: 'decided',
    date: '2026-01-05',
    superseded: true,
    superseded_by: [{ id: 'F-2', title: 'Synthetic new choice' }],
    supersedes: [],
  },
  {
    id: 'F-3',
    kind: 'decision',
    title: 'Synthetic suggestion',
    status: 'proposed',
    date: null,
    superseded: false,
    superseded_by: [],
    supersedes: [],
  },
];

const BASE = {
  question: null,
  options: [],
  outcome: null,
  body: null,
  recorded_text: null,
  heading: null,
  who: null,
  amends: [],
  addenda: [],
  source: null,
  recorded_by: 'claude',
  recorded_at: 1_760_000_000_000,
  links: [],
};

const DETAILS: Record<string, unknown> = {
  'F-1': {
    ...ROWS[1],
    ...BASE,
    question: 'Which synthetic thing do we use?',
    words: { text: 'Use the old thing.\n  Keep  the spacing. <b>not html</b>', label: 'owner', confirmed: true },
    reading: 'Claude reads this as: pick the old thing.',
    options: ['old thing', 'new thing'],
    links: [{ ty: 'sparked', dir: 'out', id: 'FT-1', kind: 'task', title: 'Synthetic follow-up task' }],
  },
  'F-2': {
    ...ROWS[0],
    ...BASE,
    words: { text: 'Said in chat: use the new thing.', label: 'relayed', confirmed: false },
    reading: 'A reading of the new thing.',
  },
  'F-3': { ...ROWS[2], ...BASE, words: null, reading: 'Claude suggests something.' },
};

/** Install the decisions mock on top of the shared one; returns every request. */
async function mockDecisions(page: Page, state: MockState) {
  const seen: { method: string; url: string }[] = [];
  await page.route('**/api/v1/decisions**', async (route: Route) => {
    const req = route.request();
    seen.push({ method: req.method(), url: req.url() });
    const json = (status: number, body: unknown) =>
      route.fulfill({ status, contentType: 'application/json', headers: { 'cache-control': 'no-store' }, body: JSON.stringify(body) });
    if (!state.signedIn) return json(401, { error: 'sign_in_required' });
    const u = new URL(req.url());
    const id = u.pathname.split('/api/v1/decisions/')[1];
    if (id) {
      const d = DETAILS[decodeURIComponent(id)];
      return d ? json(200, d) : json(404, { error: 'not_found' });
    }
    const q = (u.searchParams.get('q') ?? '').toLowerCase();
    const s = u.searchParams.get('status') ?? '';
    const rows = ROWS.filter(
      (r) =>
        (!q || r.title.toLowerCase().includes(q)) &&
        (!s || r.status === s || (s === 'superseded' && r.superseded)),
    );
    return json(200, { total: rows.length, truncated: false, rows });
  });
  return seen;
}

async function open(page: Page, path = '/decisions') {
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  const seen = await mockDecisions(page, state);
  await page.goto(path);
  return { state, seen };
}

test('the list shows every decision, newest first, and greys the superseded one with a link to its replacement', async ({ page }) => {
  await open(page);
  const main = page.getByRole('main');
  await expect(main.getByRole('heading', { name: 'Decisions' })).toBeVisible();
  const rows = main.locator('li.row');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('F-2');
  await expect(rows.nth(1)).toContainText('F-1');
  const old = main.locator('li.row[data-superseded="true"]');
  await expect(old).toHaveCount(1);
  await expect(old).toContainText('F-1');
  await expect(old).toContainText('Superseded');
  await old.getByRole('link', { name: /F-2 Synthetic new choice/ }).click();
  await expect(page).toHaveURL(/\/decisions\?id=F-2$/);
  await expect(main.getByRole('heading', { name: 'Synthetic new choice' })).toBeVisible();
});

test('a suggestion is never shown as a decision', async ({ page }) => {
  await open(page);
  const row = page.locator('li.row', { hasText: 'F-3' });
  await expect(row).toContainText('A suggestion, not decided');
  await expect(row).not.toContainText(/^Decided/);
  await row.getByRole('link').first().click();
  await expect(page.getByRole('main')).toContainText('A suggestion, not decided');
  await expect(page.getByTestId('words')).toContainText('No exact words are recorded');
});

test('search and the status filter ask the server, and say so when nothing matches', async ({ page }) => {
  const { seen } = await open(page);
  const main = page.getByRole('main');
  await main.getByLabel('Search decisions').fill('old');
  await expect(main.locator('li.row')).toHaveCount(1);
  await expect(main.locator('li.row')).toContainText('F-1');
  expect(seen.some((r) => r.url.includes('q=old'))).toBe(true);
  await main.getByLabel('Search decisions').fill('');
  await expect(main.locator('li.row')).toHaveCount(3);
  await main.getByLabel('Status').selectOption('superseded');
  await expect(main.locator('li.row')).toHaveCount(1);
  expect(seen.some((r) => r.url.includes('status=superseded'))).toBe(true);
  await main.getByLabel('Search decisions').fill('nothing like this');
  await expect(main).toContainText('Nothing matches');
});

test('his exact words and the reading are two separate blocks, each with its label', async ({ page }) => {
  await open(page, '/decisions?id=F-1');
  const words = page.getByTestId('words');
  const reading = page.getByTestId('reading');
  await expect(words).toBeVisible();
  await expect(reading).toBeVisible();
  await expect(words.getByRole('heading', { name: "Flynn's exact words" })).toBeVisible();
  await expect(reading.getByRole('heading', { name: "Claude's reading" })).toBeVisible();
  await expect(words).toContainText("Flynn's exact words, as he typed them");
  await expect(words.getByRole('heading', { name: 'Words as relayed' })).toHaveCount(0);
  // the words are in the words block only, the reading in the reading block only
  await expect(words).toContainText('Use the old thing.');
  await expect(words).not.toContainText('Claude reads this');
  await expect(reading).toContainText('Claude reads this as: pick the old thing.');
  await expect(reading).not.toContainText('Use the old thing.');
  // the blocks are siblings, not nested
  expect(await words.locator('[data-testid="reading"]').count()).toBe(0);
  expect(await reading.locator('[data-testid="words"]').count()).toBe(0);
  // exactly as stored: spacing kept, and markup is shown as text, not run
  const text = await words.locator('blockquote').innerText();
  expect(text).toBe('Use the old thing.\n  Keep  the spacing. <b>not html</b>');
  await expect(words.locator('b')).toHaveCount(0);
  // the question, options and the link out
  await expect(page.getByRole('main')).toContainText('Which synthetic thing do we use?');
  await expect(page.getByRole('main')).toContainText('new thing');
  // another item opens on its own page (/i/<id>); decision links stay as they are
  const item = page.getByRole('main').getByRole('link', { name: /FT-1 Synthetic follow-up task/ });
  await expect(item).toHaveAttribute('href', '/i/FT-1');
});

test('relayed words say they are relayed and not confirmed; a superseded detail links to what replaced it', async ({ page }) => {
  await open(page, '/decisions?id=F-2');
  const relayed = page.getByTestId('words');
  // not confirmed: the heading must not claim they are his exact words
  await expect(relayed.getByRole('heading', { name: 'Words as relayed (not confirmed by Flynn)' })).toBeVisible();
  await expect(relayed.getByRole('heading', { name: "Flynn's exact words" })).toHaveCount(0);
  await expect(page.getByTestId('words')).toContainText('Said in chat, relayed by Claude');
  await expect(page.getByTestId('words')).toContainText('has not confirmed');
  await expect(page.getByTestId('superseded')).toHaveCount(0);
  await page.getByRole('main').getByRole('link', { name: /F-1 Synthetic old choice/ }).click();
  await expect(page).toHaveURL(/id=F-1$/);
  const sup = page.getByTestId('superseded');
  await expect(sup).toContainText('Superseded');
  await sup.getByRole('link', { name: /F-2/ }).click();
  await expect(page).toHaveURL(/id=F-2$/);
});

test('confirmed words (owner_confirmed) keep the exact-words heading; unlabelled words do not', async ({ page }) => {
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await mockDecisions(page, state);
  DETAILS['F-5'] = { ...ROWS[0], ...BASE, id: 'F-5', words: { text: 'Confirmed later.', label: 'owner_confirmed', confirmed: true }, reading: null };
  DETAILS['F-6'] = { ...ROWS[0], ...BASE, id: 'F-6', words: { text: 'No label here.', label: null, confirmed: false }, reading: null };
  await page.goto('/decisions?id=F-5');
  const w = page.getByTestId('words');
  await expect(w.getByRole('heading', { name: "Flynn's exact words" })).toBeVisible();
  await expect(w).toContainText('confirmed by Flynn');
  await page.goto('/decisions?id=F-6');
  await expect(page.getByTestId('words').getByRole('heading', { name: 'Words as relayed (not confirmed by Flynn)' })).toBeVisible();
  await expect(page.getByTestId('words')).toContainText('No label is recorded');
});

test('an unknown decision says not found', async ({ page }) => {
  await open(page, '/decisions?id=F-99');
  await expect(page.getByRole('main')).toContainText('There is no decision F-99');
});

test('every control is at least 44 px, and the screen only reads', async ({ page }) => {
  const { seen } = await open(page);
  const main = page.getByRole('main');
  await expect(main.locator('li.row')).toHaveCount(3);
  const small = async (loc: ReturnType<Page['locator']>) => {
    const n = await loc.count();
    const bad: string[] = [];
    for (let i = 0; i < n; i++) {
      const b = await loc.nth(i).boundingBox();
      if (!b || b.height < 43.5 || b.width < 43.5) bad.push(`${i}: ${b ? `${Math.round(b.width)}x${Math.round(b.height)}` : 'hidden'}`);
    }
    return bad;
  };
  expect(await small(main.locator('input, select, a.open, a.chip'))).toEqual([]);
  await main.locator('a.open').first().click();
  await expect(page.getByTestId('words')).toBeVisible();
  expect(await small(main.locator('a.back, a.chip, button'))).toEqual([]);
  expect(seen.every((r) => r.method === 'GET')).toBe(true);
});

test('All screens has one Decisions entry and it opens the register', async ({ page }) => {
  await open(page, '/more');
  const entry = page.getByRole('main').getByRole('button', { name: /Decisions/ });
  await expect(entry).toHaveCount(1);
  await entry.click();
  await expect(page).toHaveURL(/\/decisions$/);
  await expect(page.getByRole('main').getByRole('heading', { name: 'Decisions' })).toBeVisible();
  // All screens stays lit while the register is open
  const nav = await openMenu(page);
  await expect(nav.getByRole('link', { name: 'All screens' })).toHaveAttribute('aria-current', 'page');
  // no other nav entry for it
  await expect(nav.getByRole('link', { name: 'Decisions' })).toHaveCount(0);
});

test('signed out, the register is not shown: the page goes to sign-in', async ({ page }) => {
  const state = newState({ signedIn: false });
  await mockApi(page, state);
  await mockDecisions(page, state);
  await page.goto('/decisions');
  await expect(page).toHaveURL(/\/signin$/);
  await expect(page.getByText('Synthetic new choice')).toHaveCount(0);
});

test('ids and addresses in a decision are links, the words kept exactly (FT-1677)', async ({ page }) => {
  const state = newState({ signedIn: true });
  await mockApi(page, state);
  await mockDecisions(page, state);
  const text = 'Do FT-2 first,  see https://example.test/why <b>x</b>';
  await page.route('**/api/v1/decisions/F-7', (route) =>
    route.fulfill({ json: { ...ROWS[0], ...BASE, id: 'F-7', words: { text, label: 'owner', confirmed: true }, reading: 'Replaces D-90.' } }),
  );
  await page.goto('/decisions?id=F-7');
  const words = page.getByTestId('words');
  await expect(words.getByRole('link', { name: 'FT-2' })).toHaveAttribute('href', '/i/FT-2');
  await expect(words.getByRole('link', { name: 'https://example.test/why' })).toHaveAttribute('href', 'https://example.test/why');
  expect(await words.locator('blockquote').innerText()).toBe(text);
  await expect(page.getByTestId('reading').getByRole('link', { name: 'D-90' })).toHaveAttribute('href', '/i/D-90');
});
