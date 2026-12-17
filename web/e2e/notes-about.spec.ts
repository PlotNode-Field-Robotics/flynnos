import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// "Notes about this" (FT-865, mockup 2): a ticket page lists the notes linked
// to it, says who wrote each, and "+ Note about this" writes a note of
// Flynn's already linked to the ticket. Synthetic data only; the real routes
// are tested in Rust.

const itemArea = (page: Page) => ((page.viewportSize()?.width ?? 0) >= 1100 ? page.locator('[data-ticket-pane]') : page.getByRole('main'));

const T = Date.UTC(2026, 11, 14, 12, 0, 0);
const NOTE = {
  id: 'NT-5',
  v: 'v:1',
  title: 'Synthetic bench measurements',
  first_line: 'Shelf 30 cm deep',
  preview: 'Shelf 30 cm deep, 120 cm wide.',
  tags: [],
  pinned: false,
  archived: false,
  for: 'flynn',
  label: null,
  source: 'mcp',
  author: 'helper-a',
  mine: false,
  ticks: { done: 0, all: 0 },
  photos: 0,
  about: [{ id: 'FT-1', kind: 'task', title: 'Change the synthetic generator oil', link: 'LK-9' }],
  created_ms: T,
  updated_ms: T,
};

test('a ticket lists the notes about it, with who wrote each', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1', { notes: [NOTE] });
  const section = itemArea(page).getByTestId('notes-about');
  await expect(section.getByRole('link', { name: /Synthetic bench measurements/ })).toContainText('Agent: helper-a');
  expect(state.calls).toContain('GET /notes');
  await section.getByRole('link', { name: /Synthetic bench measurements/ }).click();
  await expect(page).toHaveURL(/\/notes\?id=NT-5$/);
});

test('+ Note about this writes a note linked to the ticket', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  const section = itemArea(page).getByTestId('notes-about');
  await expect(section).toContainText('No notes about this yet.');
  await section.getByRole('button', { name: '+ Note about this' }).click();
  await section.getByRole('textbox', { name: 'Note about FT-1' }).fill('a synthetic note about the oil');
  await section.getByRole('button', { name: 'Save note' }).click();
  await expect.poll(() => state.commands.length).toBeGreaterThan(0);
  const sent = JSON.stringify(state.commands[0]);
  expect(sent).toContain('"kind":"note"');
  expect(sent).toContain('"type":"about","to":"FT-1"');
  expect(sent).toContain('a synthetic note about the oil');
});
