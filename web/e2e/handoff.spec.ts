import { expect, openShell, test } from './fixtures';

// Portal stage 7: Hand to Claude, the drop box on the item page. The API is
// the mock in mockapi.ts (synthetic data); the route, its rights and the brief
// section are tested in Rust.

test('a note about an item is handed over, once, with the item id and no kind', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1');
  await page.getByTestId('handoff-open').click();
  await page.getByLabel('Note for Claude about FT-1').fill('  look at the oil level\nafter the weekend  ');
  await page.getByRole('button', { name: 'Send' }).click();
  await expect(page.getByTestId('handoff-done')).toContainText('Handed over');
  await expect(page.getByTestId('handoff-done')).toContainText('waiting for the agent');
  expect(state.handoffs).toHaveLength(1);
  expect(state.handoffs[0]!.about).toBe('FT-1');
  expect(state.handoffs[0]!.note).toBe('look at the oil level\nafter the weekend');
  expect(state.handoffs[0]!.key).toMatch(/^portal-hand-/);
  // the box is empty again for the next note
  await expect(page.getByLabel('Note for Claude about FT-1')).toHaveValue('');
});

test('Send needs a note, and a refusal says so without losing the text', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1', { handoffMode: 'refused' });
  await page.getByTestId('handoff-open').click();
  const send = page.getByRole('button', { name: 'Send' });
  await expect(send).toBeDisabled();
  await page.getByLabel('Note for Claude about FT-1').fill('   ');
  await expect(send).toBeDisabled();
  await page.getByLabel('Note for Claude about FT-1').fill('keep this text');
  await send.click();
  await expect(page.getByRole('alert')).toContainText('cannot take a hand-off');
  await expect(page.getByLabel('Note for Claude about FT-1')).toHaveValue('keep this text');
  expect(state.handoffs).toEqual([]);
});

test('a try with no answer is safe to repeat: the same key, filed once', async ({ page }) => {
  const state = await openShell(page, '/i/FT-1', { handoffMode: 'drop' });
  await page.getByTestId('handoff-open').click();
  await page.getByLabel('Note for Claude about FT-1').fill('ring the electrician');
  await page.getByRole('button', { name: 'Send' }).click();
  await expect(page.getByRole('alert')).toContainText('safe');
  expect(state.handoffs).toHaveLength(1);
  // the connection comes back; the same note goes again under the same key
  state.handoffMode = 'ok';
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(page.getByTestId('handoff-done')).toContainText('Already handed over');
  expect(state.handoffs).toHaveLength(1);
});

test('an idea, a closed item and a missing session get no hand-off box', async ({ page }) => {
  await openShell(page, '/i/FT-5');
  await expect(page.getByTestId('item-id')).toHaveText('FT-5');
  await expect(page.getByTestId('handoff')).toHaveCount(0);
  await page.goto('/i/FT-6');
  await expect(page.getByTestId('item-id')).toHaveText('FT-6');
  await expect(page.getByTestId('handoff')).toHaveCount(0);
});
