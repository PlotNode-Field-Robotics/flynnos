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
