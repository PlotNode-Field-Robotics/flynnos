import { expect, openShell, test } from './fixtures';

// Guides (/guides, FT-1038): bench-instrument setups drawn over the panel
// picture. The steps ship with the app (web/src/guides/*.json); nothing here
// is asked of the server.

test('the list shows the OWON guide and opens it', async ({ page }) => {
  const state = await openShell(page, '/guides');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Guides');
  await page.locator('[data-guide="owon-xdm1241"]').click();
  await expect(page).toHaveURL(/\/guides\?g=owon-xdm1241$/);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('OWON XDM1241 meter guide');
  expect(state.calls.filter((c) => c.includes('guide'))).toEqual([]);
});

test('a test walks step by step, lights the spot and wakes the meter after power', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=resistance');
  const card = page.getByTestId('card');
  await expect(card.getByTestId('stepno')).toHaveText(/^Step 1 of \d+$/);
  await expect(card).toContainText('Safety.');
  // step 1 is about the back panel: the picture is the back, its sockets lit
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'rear');
  await expect(page.locator('.spot.on')).toHaveCount(2);
  // walk to the power step, then the auto power-off step follows it
  for (let i = 0; i < 4; i++) await card.getByRole('button', { name: 'Next' }).click();
  await expect(card.getByTestId('steptext')).toContainText('round power button');
  await card.getByRole('button', { name: 'Next' }).click();
  await expect(card.getByTestId('steptext')).toContainText('turns itself off');
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'front');
  await expect(page.locator('[data-spot="pwr"]')).toHaveClass(/\bon\b/);
});

test('every test has the auto power-off step right after power', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241');
  const buttons = page.getByTestId('tests').getByRole('button');
  const n = await buttons.count();
  expect(n).toBe(10);
  for (let t = 0; t < n; t++) {
    await buttons.nth(t).click();
    const card = page.getByTestId('card');
    let found = false;
    for (let i = 0; i < 30; i++) {
      const text = (await card.getByTestId('steptext').textContent()) ?? '';
      if (text.includes('round power button')) {
        await card.getByRole('button', { name: 'Next' }).click();
        await expect(card.getByTestId('steptext')).toContainText('turns itself off');
        found = true;
        break;
      }
      if ((await card.getByRole('button', { name: 'Start over' }).count()) > 0) break;
      await card.getByRole('button', { name: 'Next' }).click();
    }
    expect(found, `test ${t}`).toBe(true);
  }
});

test('a typed reading gets a verdict, and the place survives a reload', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=resistance');
  const card = page.getByTestId('card');
  while (!(await card.locator('input').count())) await card.getByRole('button', { name: 'Next' }).click();
  await card.locator('input').fill('1.0002');
  await expect(card.getByTestId('verdict')).toHaveText(/^Pass/);
  await card.locator('input').fill('1.2');
  await expect(card.getByTestId('verdict')).toHaveText(/^Outside/);
  const where = await card.getByTestId('stepno').textContent();
  await page.reload();
  await expect(page.getByTestId('card').getByTestId('stepno')).toHaveText(where ?? '');
  await expect(page.getByTestId('card').locator('input')).toHaveValue('1.2');
});

test('explore names a tapped key, and the side switch shows the back', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=dcv');
  await page.getByRole('button', { name: 'Explore' }).click();
  // explore starts on the side the step was on (step 1 of DC voltage is the back)
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'rear');
  await page.getByRole('group', { name: 'Side' }).getByRole('button', { name: 'Front' }).click();
  await page.locator('[data-spot="com"]').click();
  await expect(page.getByTestId('info')).toContainText('COM jack (black)');
  await page.getByRole('group', { name: 'Side' }).getByRole('button', { name: 'Back' }).click();
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'rear');
  await page.locator('[data-spot="usbb"]').click();
  await expect(page.getByTestId('info')).toContainText('Communication interface');
});

test('the picture fits the page width, with no sideways scroll', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=resistance');
  await expect(page.locator('.spot.on').first()).toBeVisible();
  const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(over).toBeLessThanOrEqual(1);
  for (const b of await page.getByTestId('card').getByRole('button').all()) {
    expect((await b.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
});

test('an unknown guide says so and lists the guides', async ({ page }) => {
  await openShell(page, '/guides?g=nope');
  await expect(page.getByRole('alert')).toContainText('No guide by that name');
  await expect(page.locator('[data-guide="owon-xdm1241"]')).toBeVisible();
});
