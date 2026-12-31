import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Kora's page (/kora) against a mocked /api/v1/kora. All data is synthetic.

async function mockKora(page: Page, posts: unknown[], over: { phone?: boolean; snoozed_until?: number } = {}) {
  const incident = {
    id: 'sinc-1',
    devices: ['DV-1'],
    title: 'DV-1: Tentacle silent <b>x</b>',
    open: true,
    opened_ms: Date.now() - 3 * 3_600_000,
    closed_ms: null,
    what: 'Not answering',
    todo: 'Check its power and network.',
    snoozed_until: (over.snoozed_until ?? null) as number | null,
    alerted_ms: null,
  };
  await page.route('**/api/v1/kora/**', async (r) => {
    const path = new URL(r.request().url()).pathname;
    if (path.endsWith('/health'))
      return r.fulfill({
        json: { devices: [{ device: 'DV-1', name: 'Synthetic box' }] },
      });
    if (path.endsWith('/snooze')) {
      const body = r.request().postDataJSON() as { hours?: number };
      posts.push(body);
      incident.snoozed_until = body.hours === 0 ? null : Date.now() + 86_400_000;
      return r.fulfill({ json: {} });
    }
    return r.fulfill({ json: { incidents: [incident], phone: over.phone ?? true } });
  });
}

test('a phone link shows what, where, what to do and since when, and snoozes only on a tap', async ({ page }) => {
  const posts: unknown[] = [];
  await openShell(page, '/more');
  await mockKora(page, posts);
  await page.goto('/kora?id=sinc-1&do=snooze');
  const card = page.getByTestId('incident');
  await expect(card.getByRole('heading')).toHaveText('Not answering: Synthetic box');
  await expect(card).toContainText('Check its power and network.');
  await expect(card).toContainText('3 hours ago');
  await expect(card.locator('b')).toHaveCount(0);
  expect(posts).toEqual([]);
  await card.getByRole('button', { name: 'Snooze 1 day' }).click();
  await expect(card.getByTestId('snoozed')).toBeVisible();
  await card.getByRole('button', { name: 'Tell me again' }).click();
  await expect(card.getByRole('button', { name: 'Got it' })).toBeVisible();
  expect(posts).toEqual([
    { incident: 'sinc-1', hours: 24 },
    { incident: 'sinc-1', hours: 0 },
  ]);
});

test('the list opens the incident', async ({ page }) => {
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.goto('/kora');
  await page.getByTestId('problems').getByRole('link').click();
  await expect(page.getByTestId('incident')).toBeVisible();
});

test('a link to a problem Kora no longer keeps says so', async ({ page }) => {
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.goto('/kora?id=sinc-9');
  await expect(page.getByTestId('gone')).toBeVisible();
});

test('a snooze that has ended offers the buttons again', async ({ page }) => {
  await openShell(page, '/more');
  await mockKora(page, [], { snoozed_until: Date.now() - 1000 });
  await page.goto('/kora?id=sinc-1');
  await expect(page.getByRole('button', { name: 'Got it' })).toBeVisible();
  await expect(page.getByTestId('snoozed')).toHaveCount(0);
});

test('with phone notices off there is nothing to stop', async ({ page }) => {
  await openShell(page, '/more');
  await mockKora(page, [], { phone: false });
  await page.goto('/kora?id=sinc-1');
  await expect(page.getByTestId('phone-off')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Got it' })).toHaveCount(0);
});

test('signed out, a phone link asks for sign-in and shows nothing', async ({ page }) => {
  const state = await openShell(page, '/more');
  state.signedIn = false;
  await page.route('**/api/v1/kora/**', (r) => r.fulfill({ status: 401, json: { error: 'unauthorized' } }));
  await page.goto('/kora?id=sinc-1');
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  await expect(page.getByTestId('incident')).toHaveCount(0);
});

test('all devices on one page, and what was wrong on a day', async ({ page }) => {
  await openShell(page, '/more');
  const opened = new Date('2030-01-02T12:00:00').getTime();
  const incident = {
    id: 'sinc-2',
    devices: ['DV-1'],
    title: 'DV-1: 2 updates waiting',
    open: false,
    opened_ms: opened,
    closed_ms: opened + 3_600_000,
    last_ms: opened,
    playbooks: ['mac_updates_waiting'],
    alerted_ms: null,
  };
  await page.route('**/api/v1/kora/**', (r) => {
    const url = new URL(r.request().url());
    if (url.pathname.endsWith('/health'))
      return r.fulfill({
        json: {
          devices: [
            { device: 'DV-1', name: 'Synthetic box', state: 'ok', tentacle_version: '9.9.9', heartbeat_age_s: 60 },
          ],
        },
      });
    if (url.pathname.endsWith('/unexplained'))
      return r.fulfill({ json: { devices: [{ device: 'DV-1', lines: 7, new_or_rising: 1 }] } });
    return r.fulfill({ json: { incidents: url.searchParams.get('open') ? [] : [incident], phone: false } });
  });
  await page.goto('/kora?view=devices');
  const box = page.getByTestId('device');
  await expect(box).toContainText('9.9.9');
  await expect(box).toContainText('no list for this device');
  await expect(box).toContainText('7 lines, 1 kinds new or rising');
  // a closed problem is not waiting any more
  await expect(box).toContainText('none reported');
  await page.locator('input[type=date]').fill('2030-01-02');
  await expect(page.getByTestId('day')).toContainText('DV-1: 2 updates waiting');
  await page.locator('input[type=date]').fill('2030-01-04');
  await expect(page.getByTestId('day')).toContainText('no problem for that day');
});

test('an alert is marked with one tap or the keyboard, and undone', async ({ page }) => {
  const posts: unknown[] = [];
  const row = {
    id: 'wh-1',
    device: 'DV-1',
    issue: 'Disk nearly full',
    time_ms: Date.now() - 3_600_000,
    incident: 'sinc-1',
    score: { verdict: 'wrong', who: 'agent' },
  };
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.route('**/api/v1/kora/would-haves**', (r) => r.fulfill({ json: { would_haves: [row] } }));
  await page.route('**/api/v1/kora/for-you', (r) => r.fulfill({ json: { would_haves: [row], chosen: 2 } }));
  await page.route('**/api/v1/kora/score', (r) => {
    const body = r.request().postDataJSON() as { verdict?: string; undo?: boolean };
    posts.push(body);
    row.score = body.undo ? { verdict: 'wrong', who: 'agent' } : { verdict: body.verdict ?? '', who: 'flynn' };
    return r.fulfill({ json: {} });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/kora');
  const mine = page.getByTestId('for-you');
  await expect(mine).toContainText('You have marked 0 of 1.');
  await expect(mine).toContainText('1 of the chosen ones are no longer kept.');
  // an agent's mark presses nothing and offers no undo
  await expect(mine.getByRole('button', { name: 'Wrong' })).toHaveAttribute('aria-pressed', 'false');
  await expect(mine.getByRole('button', { name: 'Undo' })).toHaveCount(0);
  await expect(page.getByTestId('problems').getByRole('button', { name: 'Right' })).toHaveCount(0);
  await expect(page.getByTestId('no-marks')).toHaveText('Mark it under "For you to check", above.');
  await mine.getByRole('button', { name: 'Right' }).focus();
  await page.keyboard.press('Enter');
  await expect(mine.getByRole('button', { name: 'Right' })).toHaveAttribute('aria-pressed', 'true');
  await mine.getByRole('button', { name: 'Not worth telling me' }).click();
  await expect(mine.getByRole('button', { name: 'Not worth telling me' })).toHaveAttribute('aria-pressed', 'true');
  await mine.getByRole('button', { name: 'Undo' }).click();
  await expect(mine.getByRole('button', { name: 'Undo' })).toHaveCount(0);
  expect(posts).toEqual([
    { target: 'wh-1', verdict: 'agreed', occurrence: 0 },
    { target: 'wh-1', verdict: 'noise', occurrence: 0 },
    { target: 'wh-1', undo: true, occurrence: 0 },
  ]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});

test('a phone notice that could not be sent is said on the page', async ({ page }) => {
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.route('**/api/v1/kora/incidents**', (r) =>
    r.fulfill({
      json: {
        incidents: [],
        phone: true,
        undelivered: [{ incident: 'inc-1', title: 'Synthetic box: disk trouble', since_ms: Date.now() - 3_600_000 }],
      },
    }),
  );
  await page.goto('/kora');
  await expect(page.getByTestId('undelivered')).toContainText('Synthetic box: disk trouble');
});

test('each mark row is inside its problem, says which alert, and one for you is not drawn twice', async ({ page }) => {
  const at = new Date('2030-01-02T03:04:00').getTime();
  const row = (id: string, issue: string, time_ms = at) => ({ id, device: 'DV-1', issue, time_ms, incident: 'sinc-1' });
  const said = 'Warn mode: Kora would have opened a ticket: Kora: DV-1: 5 updates pending';
  const rows = [row('wh-1', said), row('wh-2', said, at + 3_600_000), row('wh-3', '5 updates pending'), row('wh-4', 'Marked above')];
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.route('**/api/v1/kora/would-haves**', (r) => r.fulfill({ json: { would_haves: [...rows, rows[2]] } }));
  await page.route('**/api/v1/kora/for-you', (r) => r.fulfill({ json: { would_haves: [rows[3]], chosen: 1 } }));
  await page.goto('/kora');
  await expect(page.getByRole('heading', { name: 'Open problems' })).toBeVisible();
  const card = page.getByTestId('problems').locator('li.card');
  await expect(card).toHaveCount(1);
  const marks = card.getByTestId('problem-alert');
  await expect(marks).toHaveCount(3);
  await expect(marks.nth(0)).toContainText('Would open a ticket: 5 updates pending (');
  await expect(marks.nth(0)).not.toContainText('Warn mode');
  // regression_2010_two_rows_told_apart: the report and the ticket of one problem
  await expect(marks.nth(2)).toContainText('Would report: 5 updates pending (');
  expect(await marks.nth(0).locator('span').first().innerText()).not.toBe(await marks.nth(1).locator('span').first().innerText());
  await expect(marks.nth(1).getByRole('button', { name: 'Right' })).toBeVisible();
});

test('regression_2010_a_fix_is_not_called_a_report', async ({ page }) => {
  const at = new Date('2030-01-02T03:04:00').getTime();
  const row = (id: string, issue: string, actions: string[]) => ({ id, device: 'DV-1', issue, time_ms: at, incident: 'sinc-1', actions });
  const rows = [row('wh-1', 'Kora would have opened a ticket: unit down', ['open_ticket']), row('wh-2', 'unit down', ['restart_unit'])];
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.route('**/api/v1/kora/would-haves**', (r) => r.fulfill({ json: { would_haves: rows } }));
  await page.route('**/api/v1/kora/for-you', (r) => r.fulfill({ json: { would_haves: [], chosen: 0 } }));
  await page.goto('/kora');
  await expect(page.getByTestId('problem-alert').nth(1)).toContainText('Would act: unit down (');
});

test('regression_2010_past_500_alerts_the_card_does_not_say_none_is_kept', async ({ page }) => {
  const rows = Array.from({ length: 500 }, (_, i) => ({ id: `wh-${i}`, device: 'DV-1', issue: 'other', time_ms: 1, incident: 'sinc-other' }));
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.route('**/api/v1/kora/would-haves**', (r) => r.fulfill({ json: { would_haves: rows } }));
  await page.route('**/api/v1/kora/for-you', (r) => r.fulfill({ json: { would_haves: [], chosen: 0 } }));
  await page.goto('/kora');
  await expect(page.getByTestId('no-marks')).toHaveText('Nothing to mark here: this page shows only the newest 500 alerts.');
});

test('a problem whose alerts are no longer kept shows no mark buttons', async ({ page }) => {
  await openShell(page, '/more');
  await mockKora(page, []);
  await page.route('**/api/v1/kora/would-haves**', (r) => r.fulfill({ json: { would_haves: [] } }));
  await page.route('**/api/v1/kora/for-you', (r) => r.fulfill({ json: { would_haves: [], chosen: 0 } }));
  await page.goto('/kora');
  await expect(page.getByTestId('problems').locator('li')).toHaveCount(1);
  await expect(page.getByTestId('problems').getByRole('button')).toHaveCount(0);
  // regression_2010_no_buttons_says_why
  await expect(page.getByTestId('no-marks')).toHaveText('Nothing to mark: Kora keeps no alert for this one.');
});

test('a day names the failed unit and says when each problem began', async ({ page }) => {
  await openShell(page, '/more');
  const opened = new Date('2030-01-02T12:00:00').getTime();
  const one = { devices: ['DV-1'], open: false, opened_ms: opened, closed_ms: opened + 1000, alerted_ms: null };
  const incidents = [
    { ...one, id: 'sinc-3', title: "DV-1: Failed with result 'exit-code'.", units: ['synthetic-backup.service'] },
    { ...one, id: 'sinc-4', title: 'DV-1: silent', what: 'Not answering' },
  ];
  await page.route('**/api/v1/kora/**', (r) => {
    const path = new URL(r.request().url()).pathname;
    if (path.endsWith('/health')) return r.fulfill({ json: { devices: [] } });
    if (path.endsWith('/unexplained')) return r.fulfill({ json: { devices: [] } });
    return r.fulfill({ json: { incidents, phone: false } });
  });
  await page.goto('/kora?view=devices');
  await page.locator('input[type=date]').fill('2030-01-02');
  const day = page.getByTestId('day');
  await expect(day.getByRole('link').filter({ hasText: 'Failed with result' })).toContainText('(synthetic-backup.service)');
  await expect(day.getByRole('link').filter({ hasText: 'Not answering' })).toContainText(/Since .*12:00/);
});
