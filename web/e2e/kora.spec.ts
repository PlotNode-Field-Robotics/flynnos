import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Kora's page (/kora) against a mocked /api/v1/kora. All data is synthetic.

async function mockKora(page: Page, posts: unknown[]) {
  const incident = {
    id: 'sinc-1',
    devices: ['DV-1'],
    title: 'DV-1: Tentacle silent <b>x</b>',
    open: true,
    opened_ms: Date.now() - 3 * 3_600_000,
    closed_ms: null,
    what: 'Not answering',
    todo: 'Check its power and network.',
    snoozed_until: null as number | null,
    alerted_ms: null,
  };
  await page.route('**/api/v1/kora/**', async (r) => {
    const path = new URL(r.request().url()).pathname;
    if (path.endsWith('/health')) return r.fulfill({ json: { devices: [{ device: 'DV-1', name: 'Synthetic box' }] } });
    if (path.endsWith('/snooze')) {
      const body = r.request().postDataJSON() as { hours?: number };
      posts.push(body);
      incident.snoozed_until = body.hours === 0 ? null : Date.now() + 86_400_000;
      return r.fulfill({ json: {} });
    }
    return r.fulfill({ json: { incidents: [incident] } });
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
