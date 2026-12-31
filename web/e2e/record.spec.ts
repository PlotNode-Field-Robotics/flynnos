import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Record pages in plain words (N13) and an epic's children (N12). Synthetic data only.

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);
const field = (name: string, type: string, value: unknown, prov = 'flynn') => ({ name, type, value, prov });
const record = (id: string, kind: string, fields: unknown[], over: Record<string, unknown> = {}) => ({
  id,
  kind,
  v: 'v:1',
  title: `Synthetic ${kind}`,
  created: T0,
  updated: T0,
  closed: null,
  provenance: { by: 'desk-a', prov: 'agent' },
  fields,
  parent: null,
  children: [],
  links: [],
  attachments: [],
  history: [],
  ...over,
});
const open = (page: Page, id: string, detail: unknown) => openShell(page, `/i/${id}`, { detail: { [id]: detail } } as never);
const noSidewaysScroll = async (page: Page) =>
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1)).toBe(true);

test('a status update reads in plain words, a linked record by its title, internals under Details', async ({ page }) => {
  await open(
    page,
    'SU-1',
    record(
      'SU-1',
      'status_update',
      [field('project', 'ref', 'PJ-1'), field('health', 'enum', 'on_track'), field('session', 'text', 's-0000-test', 'agent'), field('gotcha', 'bool', false)],
      { links: [{ ty: 'about', dir: 'out', says: 'about', id: 'PJ-1', kind: 'project', title: 'Synthetic shed' }] },
    ),
  );
  const facts = page.getByTestId('fields');
  await expect(facts.locator('[data-field="health"]')).toHaveText('On track');
  await expect(facts.locator('[data-field="project"]').getByRole('link', { name: 'Synthetic shed' })).toHaveAttribute('href', '/i/PJ-1');
  const details = page.getByTestId('record-details');
  await expect(details.locator('[data-field="session"]')).toBeHidden();
  // the fold opens from the keyboard
  await details.locator('summary').focus();
  await page.keyboard.press('Enter');
  await expect(details.locator('[data-field="session"]')).toHaveText('s-0000-test');
  await expect(details.locator('[data-field="gotcha"]')).toHaveText('No');
  await noSidewaysScroll(page);
});

test('a decision, a device and an asset take the same layout', async ({ page }) => {
  const cases = [
    { id: 'D-1', kind: 'decision', f: field('words_label', 'enum', 'owner_confirmed'), text: 'You, with your passkey' },
    { id: 'DV-1', kind: 'device', f: field('state', 'enum', 'ready'), text: 'Ready' },
    { id: 'AS-1', kind: 'asset', f: field('lifecycle', 'enum', 'in_service'), text: 'In service' },
  ];
  for (const c of cases) {
    await open(page, c.id, record(c.id, c.kind, [c.f]));
    await expect(page.getByTestId('fields').locator(`[data-field="${c.f.name}"]`)).toHaveText(c.text);
    await expect(page.getByTestId('record-details')).toHaveCount(0);
    await noSidewaysScroll(page);
  }
});

test('a kind with no layout of its own keeps the field grid', async ({ page }) => {
  await open(page, 'RL-1', record('RL-1', 'rule', [field('state', 'enum', 'confirmed')]));
  await expect(page.getByTestId('fields').locator('[data-field="state"]')).toBeVisible();
  await expect(page.locator('dl')).toHaveCount(0);
});

test('an epic counts its children, lists the open ones and folds the closed ones', async ({ page }) => {
  const child = (id: string, status: string, closed: boolean) => ({ id, kind: 'task', title: `Synthetic ${id}`, status, closed });
  await open(
    page,
    'FT-900',
    record('FT-900', 'epic', [], { children: [child('FT-901', 'open', false), child('FT-902', 'done', true), child('FT-903', 'canceled', true)] }),
  );
  const section = page.getByTestId('children');
  await expect(page.getByTestId('children-count')).toHaveText('1 of 2 done');
  await expect(section.getByRole('link', { name: /Synthetic FT-901/ })).toBeVisible();
  await expect(section.getByRole('link', { name: /Synthetic FT-902/ })).toBeHidden();
  await section.locator('summary').focus();
  await page.keyboard.press('Enter');
  await expect(section.getByRole('link', { name: /Synthetic FT-902/ })).toBeVisible();
  await noSidewaysScroll(page);
});
