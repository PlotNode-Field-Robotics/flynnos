import { expect, test } from './fixtures';
import { LINK, addVirtualAuthenticator, mockApi, newState } from './mockapi';

// The passkey steps against Chromium's virtual authenticator (a DevTools
// feature, so this file runs on the two Chromium projects only; see
// playwright.config.ts). The auth API is mocked (mockapi.ts) and checks the
// WebAuthn client data the browser really produced. The address is `localhost`
// because a passkey's site name cannot be an IP address.
test.use({ baseURL: 'http://localhost:4173' });


const WRONG = 'fos_el_synthetic_wrong_0002';

test('a link the server refuses is said in plain words and goes only in the request body', async ({ page }) => {
  const state = await mockApi(page);
  await page.goto(`/enrol#${WRONG}`);
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('alert')).toContainText('does not work');
  expect(state.calls.filter((c) => c.startsWith('POST'))).toEqual(['POST /auth/enrol/begin']);
  for (const u of state.urls) expect(u).not.toContain(WRONG);
  expect(state.bodies.join('\n')).toContain(WRONG);
  // a failed try does not put the link back in the address bar
  expect(page.url()).not.toContain('#');
});

test('enrol, sign out, discoverable sign-in, add and remove with a fresh check, revoke a token', async ({
  page,
}) => {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page);

  // 1. enrol from the link: lands signed in on Home
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test device');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  expect(state.calls.filter((c) => c.startsWith('POST'))).toEqual(['POST /auth/enrol/begin', 'POST /auth/enrol/finish']);
  const finish = state.bodies.find((b) => b.includes('challenge_id') && b.includes('attestation_object')) ?? '';
  expect(finish).toContain(LINK);
  expect(finish).toContain('Synthetic test device');
  expect(page.url()).not.toContain('#');

  // 2. the Security page shows the new passkey
  await page.goto('/security');
  await expect(page.getByText('Synthetic test device')).toBeVisible();

  // 3. sign out, then sign in with no name typed (discoverable)
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page).toHaveURL(/\/signin$/);
  state.calls.length = 0;
  await page.getByRole('button', { name: 'Sign in with a passkey' }).click();
  // back where the person was heading
  await expect(page.getByRole('heading', { name: 'Security' })).toBeVisible();
  expect(state.calls.slice(0, 2)).toEqual(['POST /auth/signin/begin', 'POST /auth/signin/finish']);
  expect(state.lastAllow).toEqual([]); // discoverable: no list was sent

  // 4. remove a passkey: a fresh check comes first, then the removal
  state.calls.length = 0;
  await page.getByRole('button', { name: 'Remove passkey Synthetic laptop' }).click();
  expect(state.calls).not.toContain('POST /auth/passkeys/revoke'); // it asked first
  await page.getByRole('button', { name: 'Remove with a passkey check' }).click();
  await expect(page.getByText('Synthetic laptop')).toHaveCount(0);
  const at = state.calls.indexOf('POST /auth/reauth/begin');
  expect(state.calls.slice(at, at + 3)).toEqual([
    'POST /auth/reauth/begin',
    'POST /auth/reauth/finish',
    'POST /auth/passkeys/revoke',
  ]);

  // 5. add a passkey: a fresh check, then the new one
  state.calls.length = 0;
  await page.getByRole('button', { name: 'Add a passkey' }).click();
  await page.getByLabel('Name the new device').fill('Synthetic second device');
  await page.getByRole('button', { name: 'Add the passkey' }).click();
  await expect(page.getByText('Synthetic second device')).toBeVisible();
  expect(state.calls.slice(0, 4)).toEqual([
    'POST /auth/reauth/begin',
    'POST /auth/reauth/finish',
    'POST /auth/passkeys/add/begin',
    'POST /auth/passkeys/add/finish',
  ]);

  // 6. revoke an agent token: the same fresh check
  state.calls.length = 0;
  await page.getByRole('button', { name: 'Revoke token Synthetic agent' }).click();
  await page.getByRole('button', { name: 'Revoke with a passkey check' }).click();
  await expect(page.getByText('Synthetic agent')).toHaveCount(0);
  expect(state.calls.slice(0, 3)).toEqual([
    'POST /auth/reauth/begin',
    'POST /auth/reauth/finish',
    'POST /auth/tokens/revoke',
  ]);
});

test('a removal with no fresh check is refused by the server and the page says so', async ({ page }) => {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page);
  // a passkey on this authenticator first (enrol), so a re-check has one to use
  await page.goto(`/enrol#${LINK}`);
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/security');
  // the mock drops the fresh flag the moment reauth finishes
  await page.route('**/api/v1/auth/reauth/finish', async (route) => {
    state.fresh = false;
    await route.fulfill({ status: 200, contentType: 'application/json', body: '{"ok":true,"fresh_for_s":120}' });
  });
  await page.getByRole('button', { name: 'Remove passkey Synthetic laptop' }).click();
  await page.getByRole('button', { name: 'Remove with a passkey check' }).click();
  await expect(page.getByRole('alert')).toContainText('fresh passkey check');
  // still signed in, still listed
  await expect(page.getByText('Synthetic laptop').first()).toBeVisible();
});

test('sign-in also works when the server sends the full allow list (residentKey preferred)', async ({ page }) => {
  const held = await addVirtualAuthenticator(page);
  const state = await mockApi(page, newState({ discoverable: false }));
  await page.goto(`/enrol#${LINK}`);
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  state.allowIds = await held();
  expect(state.allowIds.length).toBe(1);
  await page.goto('/security');
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page).toHaveURL(/\/signin$/);
  await page.getByRole('button', { name: 'Sign in with a passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Security' })).toBeVisible();
  expect(state.lastAllow).toEqual(state.allowIds);
});

test('a device name of only spaces is refused in the Security add form too', async ({ page }) => {
  await addVirtualAuthenticator(page);
  const state = await mockApi(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/security');
  await page.getByRole('button', { name: 'Add a passkey' }).click();
  await page.getByLabel('Name the new device').fill('   ');
  await page.getByRole('button', { name: 'Add the passkey' }).click();
  await expect(page.getByRole('alert')).toContainText('name');
  expect(state.calls).not.toContain('POST /auth/reauth/begin');
});

test('after sign-in, the bare address opens this device\'s start page', async ({ page }) => {
  await addVirtualAuthenticator(page);
  await mockApi(page);
  await page.goto(`/enrol#${LINK}`);
  await page.getByLabel('Name this device').fill('Synthetic test device');
  await page.getByRole('button', { name: 'Make the passkey' }).click();
  await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
  await page.goto('/security');
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page).toHaveURL(/\/signin$/);
  await page.addInitScript(() => localStorage.setItem('flynnos.start', JSON.stringify({ v: 1, view: 'capture' })));
  // signed out on the bare address: sign-in, then back to it, then the start page
  await page.goto('/');
  await expect(page).toHaveURL(/\/signin$/);
  await page.getByRole('button', { name: 'Sign in with a passkey' }).click();
  await expect(page).toHaveURL(/\/capture$/);
});
