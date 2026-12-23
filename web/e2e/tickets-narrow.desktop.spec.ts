import { expect, openShell, test } from './fixtures';

// The New ticket form and a window that changes width under it (FT-1522).
// Desktop only: the form starts in the right pane. Every row is synthetic.

test('narrowing the window keeps what was typed in the New ticket pane', async ({ page }) => {
  await openShell(page, '/views?kind=task', {
    items: [{ id: 'FT-11', kind: 'task', title: 'Water the synthetic tomatoes', status: 'open', tags: [], updated: 1_760_000_000_000, v: 'v:1', seq: 11 }],
    head: 30,
  });
  await page.getByRole('button', { name: 'New ticket' }).click();
  const form = page.locator('[data-ticket-pane] [data-new-ticket]');
  const subject = form.getByRole('textbox', { name: /^Subject/ });
  const words = form.getByRole('textbox', { name: /^Description/ });
  await subject.fill('Order synthetic fence posts');
  await words.fill('Twelve of them, made up.');
  await form.locator('input[type="file"]').setInputFiles({ name: 'synthetic.txt', mimeType: 'text/plain', buffer: Buffer.from('synthetic') });

  for (const width of [900, 1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(page.locator('[data-split-handle]')).toHaveCount(width >= 1100 ? 1 : 0);
    await expect(subject).toHaveValue('Order synthetic fence posts');
    await expect(words).toHaveValue('Twelve of them, made up.');
    await expect(form.locator('[data-new-ticket-files]')).toContainText('synthetic.txt');
    // no second form in a sheet
    await expect(page.locator('[data-new-ticket]')).toHaveCount(1);
    await expect(page.getByRole('dialog', { name: 'New ticket' })).toHaveCount(0);
  }

  // Cancel still asks, and leaves for the list
  page.once('dialog', (d) => void d.accept());
  await form.locator('[data-new-ticket-cancel]').click();
  await expect(page.locator('[data-new-ticket]')).toHaveCount(0);
  await expect(page.locator('[data-ticket="FT-11"]')).toBeVisible();
});
