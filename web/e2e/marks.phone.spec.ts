import { expect, openShell, test } from './fixtures';
import { markRow, newState } from './mockapi';

// The notes of a GEM page as a sheet on a phone (FT-716). The page and the mark are synthetic.

const TARGET = 'gem:item-kind/demo_marks';
const DEMO = {
  kind: 'item-kind',
  slug: 'demo_marks',
  id: 'demo_marks',
  summary: 'A synthetic page for marks',
  stub: false,
  body: '# demo_marks\n\nUse a mark when words matter.\n',
};

test('on a phone the notes are a sheet that slides up, opened by the note button', async ({ page }) => {
  const base = newState();
  markRow(base, { target: TARGET, style: 'yellow', quote: 'Use a mark', note: 'A short thought.' });
  await openShell(page, '/help?p=item-kind/demo_marks', { gem: [...base.gem, DEMO], marks: base.marks });
  await page.getByRole('button', { name: 'Your notes' }).click();
  const sheet = page.getByRole('dialog', { name: 'Your notes' });
  await expect(sheet).toBeVisible();
  await expect(sheet.getByTestId('mark-state')).toHaveText('Saved');
  await expect(sheet.getByLabel('Note on this page')).toBeVisible();
  await sheet.getByRole('button', { name: /Use a mark/ }).click();
  // the sheet gives way to the page, which lights the words
  await expect(sheet).toHaveCount(0);
  await expect(page.getByTestId('help-body').locator('.mk.flash').first()).toBeVisible();
});


test('Escape closes the notes sheet and the cursor goes back to the button that opened it', async ({ page }) => {
  const base = newState();
  await openShell(page, '/help?p=item-kind/demo_marks', { gem: [...base.gem, DEMO], marks: base.marks });
  const button = page.getByRole('button', { name: 'Your notes' });
  await button.click();
  const sheet = page.getByRole('dialog', { name: 'Your notes' });
  await expect(sheet).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(sheet).toHaveCount(0);
  await expect(button).toBeFocused();
});
