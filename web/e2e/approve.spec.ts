import { expect, openMenu, test } from './fixtures';
import { APPROVAL_ID, approvalRecord, mockApi, newState } from './mockapi';

// The physical OK page (Portal stage 11) without the passkey step (that is
// approve.chromium.spec.ts). The API is mocked with one synthetic waiting
// approval whose plan sets 20 while the agent's words say 30 A. The real
// refusals (expired, replayed, wrong key, wrong challenge, cross origin, the
// Mac's session) are tested against the real routes in Rust
// (crates/flynnos-portal-api/src/approvals_tests.rs).

const PAGE = `/approve/${APPROVAL_ID}`;

// FT-541 audit (C7): the "1 thing needs you" banner is gone. A waiting
// approval is a Notifications row that opens this page and counts in the bell's
// bubble (the row itself is checked in notifications.spec.ts).
test('a waiting approval is no banner: it counts in the bell', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true, approvals: { ...newState().approvals, record: approvalRecord() } }));
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await expect(page.getByRole('link', { name: /needs? you/ })).toHaveCount(0);
  const nav = await openMenu(page);
  // the stock mock's question and device down, plus this approval
  await expect(nav.getByTestId('bell-count')).toContainText('3');
});

test('nothing waiting, no banner (no fake data)', async ({ page }) => {
  const state = await mockApi(page, newState({ signedIn: true }));
  await page.goto('/');
  await expect.poll(() => state.calls.includes('GET /approvals')).toBe(true);
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await expect(page.getByRole('link', { name: /needs you/ })).toHaveCount(0);
});

test('the page shows what the plan will run, with the agent\'s words apart', async ({ page }) => {
  const state = await mockApi(
    page,
    newState({ signedIn: true, approvals: { ...newState().approvals, record: approvalRecord() } }),
  );
  const res = await page.goto(PAGE);
  // the page's own rules: no worker at all, never framed, never cached
  const h = res?.headers() ?? {};
  expect(h['content-security-policy']).toContain("worker-src 'none'");
  expect(h['content-security-policy']).toContain("frame-ancestors 'none'");
  expect(h['x-frame-options']).toBe('DENY');
  expect(h['cache-control']).toBe('no-store');

  await expect(page.getByRole('heading', { name: 'Approve a power change?' })).toBeVisible();
  const plan = page.getByRole('region', { name: 'What will run' });
  const words = page.getByRole('region', { name: "The agent's words" });
  // the plan's value (20), not the agent's (30 A), is what will run
  await expect(plan.getByLabel('new value 20')).toBeVisible();
  await expect(plan).toContainText('inverter-a');
  await expect(plan).toContainText('charge_current_limit');
  await expect(plan).not.toContainText('30');
  await expect(words).toContainText('30 A');
  await expect(words).toContainText('Set Inverter A charge current from 40 A to 30 A');
  await expect(words).toContainText('the plan is what runs');
  await expect(page.getByRole('button', { name: 'Approve with Face ID' })).toBeEnabled();
  await expect(page.getByRole('button', { name: 'Deny with Face ID' })).toBeEnabled();
  // the address carried only the id: the request asked the server for the rest
  expect(state.calls).toContain(`POST /approvals/${APPROVAL_ID}/open`);
  // nothing was decided by opening
  expect(state.approvals.decided).toEqual([]);
  // the approval page registers no service worker
  expect(await page.evaluate(() => navigator.serviceWorker?.controller ?? null)).toBeNull();
});

test('the bare /approve path registers no worker either (its page rules forbid one)', async ({ page }) => {
  // Caddy, the service worker and the app all treat /approve itself like
  // /approve/<id>; a worker registered here would break worker-src 'none'
  // (the fixture fails the test on any CSP violation)
  const state = await mockApi(page, newState({ signedIn: true }));
  const res = await page.goto('/approve');
  expect(res?.headers()['content-security-policy']).toContain("worker-src 'none'");
  // the app has started (it asks for the waiting list once signed in)
  await expect.poll(() => state.calls.includes('GET /approvals')).toBe(true);
  const workers = await page.evaluate(async () =>
    navigator.serviceWorker ? (await navigator.serviceWorker.getRegistrations()).length : 0,
  );
  expect(workers).toBe(0);
});

test('on another device the page says to use the iPhone and offers no buttons', async ({ page }) => {
  await mockApi(
    page,
    newState({
      signedIn: true,
      approvals: { ...newState().approvals, record: approvalRecord(), thisDevice: false },
    }),
  );
  await page.goto('/');
  // its Notifications row (FT-541 audit: no banner) says which device approves
  const nav = await openMenu(page);
  await nav.getByRole('button', { name: /Notifications/ }).click();
  const row = page.getByRole('region', { name: 'Notifications' }).locator(`[data-notice="approval:${APPROVAL_ID}"]`);
  await expect(row).toContainText('on the iPhone set up for approvals');
  await page.goto(PAGE);
  await expect(page.getByRole('heading', { name: 'Open this on your iPhone' })).toBeVisible();
  await expect(page.getByRole('alert')).toContainText('Only the iPhone set up for approvals');
  await expect(page.getByRole('button', { name: /Face ID/ })).toHaveCount(0);
});

test('an unknown or malformed request id says so', async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.goto(PAGE);
  await expect(page.getByRole('heading', { name: 'No such request' })).toBeVisible();
  await page.goto('/approve/not-an-id');
  await expect(page.getByRole('heading', { name: 'No such request' })).toBeVisible();
});

test('signed out, the link goes to sign-in first', async ({ page }) => {
  await mockApi(page, newState({ signedIn: false, approvals: { ...newState().approvals, record: approvalRecord() } }));
  await page.goto(PAGE);
  await expect(page).toHaveURL(/\/signin$/);
});
