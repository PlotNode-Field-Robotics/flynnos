import { expect, openShell, test } from './fixtures';
import { LINK, mockApi, newState } from './mockapi';

// Sign-in, enrol and the Security page against the mocked auth API
// (mockapi.ts). Everything here needs no authenticator, so it runs on WebKit too
// (the passkey steps are in auth.chromium.spec.ts). The address is `localhost`
// because a passkey's site name cannot be an IP address.
test.use({ baseURL: 'http://localhost:4173' });


test('enrol reads the link from the # part, clears it, and sends it nowhere yet', async ({ page }) => {
  const state = await mockApi(page);
  await page.goto(`/enrol#${LINK}`);
  await expect(page.getByRole('button', { name: 'Make the passkey' })).toBeVisible();
  // gone from the address bar and from this history entry
  expect(page.url()).not.toContain('#');
  expect(await page.evaluate(() => location.hash)).toBe('');
  // never shown on the page
  expect(await page.content()).not.toContain(LINK);
  // and not sent to any server: no request carries it, no body either
  for (const u of state.urls) expect(u).not.toContain(LINK);
  expect(state.bodies).toEqual([]);
  // enrol needs no session, so it stays put and does not go to sign-in
  await expect(page).toHaveURL(/\/enrol$/);
});

test('enrol with no link, or a cut-short one, says so and offers sign-in', async ({ page }) => {
  await mockApi(page);
  await page.goto('/enrol');
  await expect(page.getByRole('alert')).toContainText('needs a one-time link');
  // a # change alone in the same tab is read too
  await page.goto('/enrol#abc');
  await expect(page.getByRole('alert')).toContainText('not shaped like an enrol link');
  await page.getByRole('button', { name: 'Back to sign in' }).click();
  await expect(page).toHaveURL(/\/signin$/);
});

test('the Security page lists passkeys, sessions and tokens, and ends another session without a re-check', async ({
  page,
}) => {
  const state = await openShell(page, '/security');
  await expect(page.getByRole('heading', { name: 'Security' })).toBeVisible();
  await expect(page.getByText('Synthetic phone').first()).toBeVisible();
  await expect(page.getByText('Synthetic laptop').first()).toBeVisible();
  // regression_2010: the passkey's name is said to be a passkey's, not the device's
  await expect(page.getByText('This device · signed in with the passkey “Synthetic phone”')).toBeVisible();
  await expect(page.getByText('Synthetic agent')).toBeVisible();
  // this device cannot be "ended" here (that is Sign out)
  await expect(page.getByRole('button', { name: /End the session/ })).toHaveCount(1);
  await page.getByRole('button', { name: /End the session from laptop/ }).click();
  await expect(page.getByRole('status')).toContainText('Session ended');
  await expect(page.getByRole('button', { name: /End the session/ })).toHaveCount(0);
  expect(state.calls).not.toContain('POST /auth/reauth/begin');
});

test('sign out goes to sign-in; sign out everywhere asks first', async ({ page }) => {
  const state = await openShell(page, '/security');
  await page.getByRole('button', { name: 'Sign out everywhere' }).click();
  // nothing happened yet: it asked
  expect(state.calls).not.toContain('POST /auth/signout-everywhere');
  await page.getByRole('button', { name: 'Cancel' }).click();
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page).toHaveURL(/\/signin$/);
  expect(state.calls).toContain('POST /auth/signout');

  state.signedIn = true;
  await page.goto('/security');
  await page.getByRole('button', { name: 'Sign out everywhere' }).click();
  await page.getByRole('button', { name: 'Yes, sign out everywhere' }).click();
  await expect(page).toHaveURL(/\/signin$/);
  expect(state.calls).toContain('POST /auth/signout-everywhere');
});

test('a 401 from the server mid-session sends the person to sign-in', async ({ page }) => {
  const state = await openShell(page, '/more');
  // the background index sync (Find) has been answered before the session ends,
  // so this test's own click is what meets the 401
  await expect.poll(() => state.calls.includes('GET /index')).toBe(true);
  state.signedIn = false; // the session ended on the server
  await page.getByRole('button', { name: /Security/ }).click();
  await expect(page).toHaveURL(/\/signin$/);
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  // no personal list was left on screen
  await expect(page.getByText('Synthetic phone')).toHaveCount(0);
});

test('signed out, the page does not poll the session check in a loop', async ({ page }) => {
  const state = await mockApi(page);
  await page.goto('/security'); // signed out: goes to sign-in
  await expect(page).toHaveURL(/\/signin$/);
  await page.waitForTimeout(1500);
  const checks = state.calls.filter((c) => c === 'GET /auth/security').length;
  expect(checks, state.calls.join(', ')).toBeLessThanOrEqual(2);
});

test('a signed-in device that opens an enrol link stays on /enrol and is told what to do', async ({ page }) => {
  const state = await mockApi(page, newState({ signedIn: true }));
  await page.goto(`/enrol#${LINK}`);
  await expect(page).toHaveURL(/\/enrol$/);
  await expect(page.getByRole('status')).toContainText('already signed in');
  await expect(page.getByRole('button', { name: 'Open Security' })).toBeVisible();
  expect(state.calls.filter((c) => c.startsWith('POST'))).toEqual([]);
});

test('a device name of only spaces is refused before anything is sent', async ({ page }) => {
  const state = await mockApi(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('   ');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('alert').filter({ hasText: 'a name first' })).toBeVisible();
  expect(state.calls.filter((c) => c.startsWith('POST'))).toEqual([]);
});

test('a slow session check asks nobody to sign in until it has answered (FT-2010)', async ({ page }) => {
  let release!: () => void;
  const held = new Promise<void>((r) => (release = r));
  await page.route('**/api/v1/auth/security', async (r) => {
    await held;
    await r.fulfill({ status: 401, contentType: 'application/json', body: '{"error":"sign_in_required"}' });
  });
  await page.goto('/');
  await expect(page.getByText('Checking the door')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toHaveCount(0);
  release();
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
});

test('a session check that never answers still shows the sign-in button (FT-2010)', async ({ page }) => {
  await page.clock.install();
  // never answered
  await page.route('**/api/v1/auth/security', () => new Promise<void>(() => {}));
  await page.goto('/');
  await expect(page.getByText('Checking the door')).toBeVisible();
  await page.clock.fastForward(7000);
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
});
