import { expect, openShell, test } from './fixtures';

test('the Codex search words stay over a reload (FT-2010)', async ({ page }) => {
  await openShell(page, '/codex');
  const box = page.getByRole('searchbox', { name: 'Search the Codex' });
  await box.fill('inverter');
  await expect.poll(() => page.evaluate(() => (history.state as { codex?: { q: string } } | null)?.codex?.q)).toBe('inverter');
  await page.reload();
  await expect(page.getByRole('searchbox', { name: 'Search the Codex' })).toHaveValue('inverter');
});
