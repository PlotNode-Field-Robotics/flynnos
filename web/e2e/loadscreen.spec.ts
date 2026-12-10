import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// The load screen (FT-52): shown only while Home's first data is on its way,
// gone as soon as it arrives, and still when the person wants less motion.
// Synthetic data; the answer is held by a gate the test opens.

async function held(page: import('@playwright/test').Page) {
  let open!: () => void;
  const state = newState({ signedIn: true });
  state.home.gate = new Promise<void>((r) => (open = r));
  await mockApi(page, state);
  return { open };
}

test('shows while the first data loads, with a plain label, and goes when it arrives', async ({ page }) => {
  const { open } = await held(page);
  await page.goto('/');
  const screen = page.getByTestId('load-screen');
  await expect(screen).toBeVisible();
  await expect(page.getByRole('status', { name: 'Loading FlynnOS' })).toBeVisible();
  // the art is text, hidden from screen readers
  await expect(screen.locator('[aria-hidden="true"]').first()).toContainText('█');
  await expect(page.getByRole('heading', { name: 'Since you last looked' })).toHaveCount(0);
  open();
  await expect(page.getByRole('heading', { name: 'Since you last looked' })).toBeVisible();
  await expect(screen).toHaveCount(0);
});

test('a failed first load also removes it (no fake waiting)', async ({ page }) => {
  const state = newState({ signedIn: true });
  state.home.fail = true;
  await mockApi(page, state);
  await page.goto('/');
  await expect(page.getByRole('alert').first()).toBeVisible();
  await expect(page.getByTestId('load-screen')).toHaveCount(0);
});

test('under reduced motion nothing on it animates', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const { open } = await held(page);
  await page.goto('/');
  const art = page.getByTestId('load-screen').locator('.art');
  await expect(art).toBeVisible();
  expect(await art.evaluate((el) => getComputedStyle(el).animationName)).toBe('none');
  open();
});

test('with full motion the glow animates', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  const { open } = await held(page);
  await page.goto('/');
  const art = page.getByTestId('load-screen').locator('.art');
  await expect(art).toBeVisible();
  expect(await art.evaluate((el) => getComputedStyle(el).animationName)).not.toBe('none');
  open();
});
