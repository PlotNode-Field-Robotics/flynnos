import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Kora's page (/kora) against a mocked /api/v1/kora. All data is synthetic.

const MIN = 60_000;
const HOUR = 60 * MIN;

interface Over {
  heard?: number | null;
  ingest?: 'on' | 'off';
  phone?: boolean;
  wrong?: boolean;
  alerts?: boolean;
  fail?: boolean;
  /** The id of an alert that is still going. */
  ongoing?: string;
}

function device(id: string, name: string, state: string) {
  return { device: id, name, state, tentacle_version: '9.9.9', heartbeat_age_s: 60 };
}

async function mockKora(page: Page, posts: unknown[] = [], over: Over = {}) {
  const calm = over.wrong === false;
  const now = Date.now();
  const wrong =
    over.wrong === false
      ? []
      : [
          {
            key: 'kora-1',
            incident: 'inc-1',
            who: 'Garage PC',
            what: 'Disk trouble',
            first: 'Check the disk and its cable',
            todo: 'Storage reported a fault. Check the disk and its cable.',
            since_ms: now - 2 * HOUR,
            snoozed_until: null as number | null,
          },
          {
            key: 'kora-2',
            incident: 'sinc-2',
            who: 'Kitchen Pi',
            what: 'Not answering',
            first: 'Check it has power and network',
            todo: 'No sign of life for 10 minutes. Check its power and network.',
            since_ms: now - 3 * HOUR,
            snoozed_until: null as number | null,
          },
        ];
  const alert = (id: string, incident: string, who: string, what: string, worth: boolean | null) => ({
    id,
    incident,
    who,
    what,
    at_ms: now - HOUR,
    since_ms: now - 3 * HOUR,
    ongoing: over.ongoing === id,
    ended_ms: over.ongoing === id ? null : now - HOUR,
    cleared: true,
    late: false,
    worth,
  });
  const alerts =
    over.alerts === false
      ? []
      : [
          alert('al-3', 'inc-1', 'Garage PC', 'Disk trouble', null),
          alert('al-2', 'inc-old', 'Kitchen Pi', 'A service is down', true),
          alert('al-1', 'inc-older', 'Kitchen Pi', 'Not answering', false),
        ];
  const incident = {
    id: 'inc-9',
    devices: ['DV-1'],
    title: 'DV-1: a synthetic log line <b>x</b>',
    open: true,
    opened_ms: now - HOUR,
    closed_ms: null,
    alerted_ms: null,
    playbooks: ['mac_updates_waiting'],
  };
  await page.route('**/api/v1/kora/**', async (r) => {
    const url = new URL(r.request().url());
    const path = url.pathname.replace('/api/v1/kora/', '');
    if (over.fail && path === 'page') return r.fulfill({ status: 500, json: { error: 'internal' } });
    if (path === 'page')
      return r.fulfill({
        json: {
          now_ms: Date.now(),
          heard_ms: over.heard === undefined ? Date.now() - MIN : over.heard,
          ingest: over.ingest ?? 'on',
          phone: over.phone ?? true,
          wrong,
          alerts,
          decide_on: '2027-01-14',
          undelivered: [],
        },
      });
    if (path === 'alert') {
      const body = r.request().postDataJSON() as { id: string; worth: boolean | null };
      posts.push(body);
      const a = alerts.find((x) => x.id === body.id);
      if (a) a.worth = body.worth;
      return r.fulfill({ json: {} });
    }
    if (path === 'snooze') {
      const body = r.request().postDataJSON() as { incident: string; hours?: number };
      posts.push(body);
      const w = wrong.find((x) => x.incident === body.incident);
      if (w) w.snoozed_until = body.hours === 0 ? null : Date.now() + 24 * HOUR;
      return r.fulfill({ json: {} });
    }
    if (path === 'health')
      return r.fulfill({
        json: {
          devices: [
            device('DV-1', 'Garage PC', 'trouble'),
            device('DV-2', 'Kitchen Pi', calm ? 'ok' : 'silent'),
            device('DV-3', 'Office Laptop', 'asleep'),
          ],
        },
      });
    if (path === 'unexplained') return r.fulfill({ json: { devices: [{ device: 'DV-1', lines: 7, new_or_rising: 1 }] } });
    return r.fulfill({ json: { incidents: [incident], phone: true } });
  });
}

async function open(page: Page, path = '/kora', posts: unknown[] = [], over: Over = {}) {
  await openShell(page, '/more');
  await mockKora(page, posts, over);
  await page.goto(path);
}

const status = (page: Page) => page.getByTestId('status');

test('one status line, then what may go to the phone, with no log text', async ({ page }) => {
  await open(page);
  await expect(status(page)).toContainText('2 things need you');
  await expect(status(page)).toContainText('Last heard from your devices 1 minute ago');
  const rows = page.getByTestId('wrong').getByRole('listitem');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText('Garage PC: Disk trouble');
  await expect(rows.nth(0)).toContainText('for 2 hours');
  await expect(rows.nth(0).getByText('Check the disk and its cable', { exact: true })).toBeVisible();
  // the logs' problem is not here: only the server's list is
  await expect(page.getByTestId('wrong')).not.toContainText('synthetic log line');
  await expect(rows.nth(0).getByText('Storage reported a fault')).toBeHidden();
  await rows.nth(0).locator('summary').press('Enter');
  await expect(rows.nth(0).getByText('Storage reported a fault')).toBeVisible();
  for (const gone of ['Right', 'Wrong', 'Not worth telling me'])
    await expect(page.getByRole('button', { name: gone, exact: true })).toHaveCount(0);
  await expect(page.getByText('For you to check')).toHaveCount(0);
});

test('fine only with fresh data and nothing wrong', async ({ page }) => {
  await open(page, '/kora', [], { wrong: false });
  await expect(status(page)).toContainText('All good');
  await expect(page.getByRole('heading', { name: 'Wrong now' })).toHaveCount(0);
});

test('never fine while an alert is still going, though nothing is listed', async ({ page }) => {
  await open(page, '/kora', [], { wrong: false, ongoing: 'al-2' });
  await expect(status(page)).toContainText('1 thing may still be wrong');
  await expect(page.getByText('still going')).toBeVisible();
  await expect(page.getByText('All good')).toHaveCount(0);
});

test('an alert that is listed as wrong is not counted twice', async ({ page }) => {
  await open(page, '/kora', [], { ongoing: 'al-3' });
  await expect(status(page)).toContainText('2 things need you');
});

for (const [name, over, said] of [
  ['old data', { heard: Date.now() - 2 * HOUR }, 'Kora’s data is old'],
  ['no word ever', { heard: null }, 'No word from your devices'],
  ['ingest off', { ingest: 'off' }, 'Kora is not taking new data'],
  ['an unreadable server', { fail: true }, 'Can’t read Kora'],
] as const) {
  test(`never fine with ${name}`, async ({ page }) => {
    await open(page, '/kora', [], { ...over, wrong: false });
    await expect(status(page)).toContainText(said);
    await expect(page.getByText('All good')).toHaveCount(0);
  });
}

test('offline after a good answer says it is out of date', async ({ page }) => {
  await page.clock.install();
  await open(page, '/kora', [], { wrong: false });
  await expect(status(page)).toContainText('All good');
  await page.route('**/api/v1/kora/page', (r) => r.abort());
  await page.clock.fastForward(61_000);
  await expect(status(page)).toContainText('out of date');
  await expect(page.getByRole('button', { name: 'Try again' })).toBeVisible();
});

test('a mark lands on the tapped alert, is counted, and is undone', async ({ page }) => {
  const posts: unknown[] = [];
  await open(page, '/kora', posts);
  const count = page.getByTestId('count');
  await expect(count).toHaveText('1 of 2 worth it, 1 not marked, decision on January 14');
  const rows = page.getByTestId('alerts').getByRole('listitem');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('lasted 2 hours');
  await rows.nth(0).getByRole('button', { name: 'Worth it', exact: true }).press('Enter');
  await expect(rows.nth(0).getByRole('button', { name: 'Worth it', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(count).toHaveText('2 of 3 worth it, decision on January 14');
  await rows.nth(0).getByRole('button', { name: 'Undo' }).click();
  await expect(rows.nth(0).getByRole('button', { name: 'Undo' })).toHaveCount(0);
  expect(posts).toEqual([
    { id: 'al-3', worth: true },
    { id: 'al-3', worth: null },
  ]);
});

test('a phone link lands on its alert and changes nothing until a tap', async ({ page }) => {
  const posts: unknown[] = [];
  await open(page, '/kora?id=inc-1&do=snooze', posts);
  await expect(page.getByTestId('alerts').getByRole('listitem').nth(0)).toBeFocused();
  const row = page.getByTestId('wrong').getByRole('listitem').nth(0);
  await expect(row.getByRole('button', { name: 'Got it' })).toBeVisible();
  expect(posts).toEqual([]);
  await row.getByRole('button', { name: 'Snooze 1 day' }).click();
  await expect(row.getByRole('button', { name: 'Tell me again' })).toBeVisible();
  await expect(status(page)).toContainText('1 thing needs you');
  expect(posts).toEqual([{ incident: 'inc-1', hours: 24 }]);
});

test('a device is one line, trouble first, with the rest on a tap', async ({ page }) => {
  await open(page);
  const rows = page.getByTestId('device');
  await expect(rows.nth(0).locator('summary')).toHaveText(/^\s*Kitchen Pi\s*Off, not answering\s*$/);
  await expect(rows.nth(1).locator('summary')).toHaveText(/^\s*Garage PC\s*On · updates waiting\s*$/);
  await expect(rows.nth(2).locator('summary')).toHaveText(/^\s*Office Laptop\s*Asleep\s*$/);
  await rows.nth(1).locator('summary').click();
  await expect(rows.nth(1)).toContainText('9.9.9');
  await expect(rows.nth(1)).toContainText('7 lines, 1 kinds new or rising');
  await page.getByText('What was wrong on a day').click();
  await page.locator('input[type=date]').fill('2030-01-02');
  await expect(page.getByTestId('day')).toContainText('synthetic log line');
});

test('the old list is behind a link, and its log line is only text', async ({ page }) => {
  await open(page);
  await page.getByRole('link', { name: 'What Kora noted in the logs' }).click();
  await page.getByTestId('problems').getByRole('link').click();
  const card = page.getByTestId('incident');
  await expect(card).toContainText('<b>x</b>');
  await expect(card.locator('b')).toHaveCount(0);
});

test('a link to a problem Kora no longer keeps says so', async ({ page }) => {
  await open(page, '/kora?id=sinc-gone');
  await expect(page.getByTestId('gone')).toBeVisible();
});

test('with phone notices off there is nothing to stop', async ({ page }) => {
  await open(page, '/kora?id=inc-1', [], { phone: false, alerts: false });
  await expect(page.getByTestId('phone-off')).toBeVisible();
  await expect(page.getByTestId('no-alerts')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Got it' })).toHaveCount(0);
});

test('signed out, a phone link asks for sign-in and shows nothing', async ({ page }) => {
  const state = await openShell(page, '/more');
  state.signedIn = false;
  await page.route('**/api/v1/kora/**', (r) => r.fulfill({ status: 401, json: { error: 'unauthorized' } }));
  await page.goto('/kora?id=inc-1');
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  await expect(page.getByTestId('status')).toHaveCount(0);
});

// pictures for the owner, when asked for
test('pictures', async ({ page }, info) => {
  const out = process.env.KORA_SHOTS;
  if (!out || !info.project.name.startsWith('chromium')) return;
  // every Portal theme is dark: there is no light one to draw
  for (const [name, over] of [
    ['trouble', {}],
    ['all-good', { wrong: false }],
  ] as const) {
    await open(page, '/kora', [], over);
    await expect(page.getByTestId('device')).toHaveCount(3);
    const width = page.viewportSize()?.width ?? 0;
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    await page.screenshot({ path: `${out}/kora-${name}-${width}-dark.png`, fullPage: true });
  }
});
