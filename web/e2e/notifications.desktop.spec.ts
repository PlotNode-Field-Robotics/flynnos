import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// FT-541 audit: the Notifications bubble on the rail (the docked menu made
// narrow; a big screen only). The rest is notifications.spec.ts.

test('the bubble shows on the rail too', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  const nav = page.getByRole('navigation', { name: 'Main', exact: true });
  await nav.getByRole('button', { name: 'Make the side menu narrow' }).click();
  await expect.poll(async () => Math.round((await nav.boundingBox())?.width ?? 0)).toBe(56);
  const bubble = nav.getByTestId('bell-count');
  await expect(bubble).toBeVisible();
  await expect(bubble).toContainText('2');
  await nav.getByRole('button', { name: /Notifications/ }).click();
  await expect(page.getByRole('dialog', { name: 'Notifications' }).locator('[data-notice]')).toHaveCount(2);
});
