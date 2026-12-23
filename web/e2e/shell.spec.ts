import { DRAWER_BELOW, expect, openMenu, openShell, test } from './fixtures';

const phone = (width: number) => width < DRAWER_BELOW;

test('signed out, the sign-in page is on screen at once with a big passkey button', async ({ page }) => {
  await page.goto('/');
  const button = page.getByRole('button', { name: 'Sign in with a passkey' });
  await expect(button).toBeVisible();
  const box = await button.boundingBox();
  expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
  // signed out is what the door says (the stand-in answers 401)
  await expect(page.getByRole('status')).toContainText('Signed out');
  // every screen but sign-in and enrol needs a session
  await expect(page).toHaveURL(/\/signin$/);
  // the recovery wording is one tap away
  await page.getByText('Lost your device').click();
  await expect(page.getByText('signs out every other device')).toBeVisible();
});

test('signed out, any other address goes to sign-in and sign-in is not skipped', async ({ page }) => {
  for (const path of ['/search', '/more', '/security', '/assets', '/no/such/page']) {
    await page.goto(path);
    await expect(page).toHaveURL(/\/signin$/);
    await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  }
  // nothing personal was shown
  await expect(page.getByRole('navigation')).toHaveCount(0);
});

test('the shell shows its navigation for the screen size', async ({ page }) => {
  await openShell(page);
  const width = page.viewportSize()?.width ?? 0;
  const menuButton = page.getByRole('button', { name: 'Open menu' });
  if (phone(width)) {
    // a phone: the side menu is a drawer behind the top bar's menu button
    await expect(page.getByRole('navigation', { name: 'Main', exact: true })).toBeHidden();
    await expect(menuButton).toBeVisible();
  } else {
    await expect(page.getByRole('navigation', { name: 'Main', exact: true })).toBeVisible();
    await expect(menuButton).toBeHidden();
  }
});

test('each view opens from the nav and says why it is empty', async ({ page }) => {
  await openShell(page);
  // (Search and Capture are no longer in the menu: the top bar's icons, sidebar.spec.ts and capture-dialog.spec.ts)
  for (const [label, path, text] of [
    ['Assets', '/assets', 'Assets has no screen of its own yet'],
    ['All screens', '/more', 'This build'],
    ['Home', '/', 'Since you last looked'],
  ] as const) {
    const nav = await openMenu(page);
    await nav.getByRole('link', { name: label }).click();
    await expect(page).toHaveURL(path);
    await expect(page.getByRole('main')).toContainText(text);
    await expect((await openMenu(page)).getByRole('link', { name: label })).toHaveAttribute('aria-current', 'page');
    if (phone(page.viewportSize()?.width ?? 0)) await page.keyboard.press('Escape');
  }
});

test('Home shows the real state of the door and no sample numbers', async ({ page }) => {
  await openShell(page);
  await expect(page.getByText('Answering')).toBeVisible();
  // the build id on the page is the one written to dist/build.json
  const build = await (await page.request.get('/build.json')).json();
  await expect(page.getByRole('main')).toContainText(build.build_id);
});

test('detail opens as a sheet from the URL and closes with Escape', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /This build/ }).click();
  await expect(page).toHaveURL(/\?sheet=build$/);
  const sheet = page.getByRole('dialog', { name: 'This build' });
  await expect(sheet).toBeVisible();
  await expect(sheet).toContainText('Newest on the server');
  await page.keyboard.press('Escape');
  await expect(sheet).toBeHidden();
  await expect(page).toHaveURL(/\/more$/);
});

test('a missing hashed file is a 404, never the app', async ({ page }) => {
  for (const path of ['/_app/missing.js', '/_app/x/y.css', '/missing.js']) {
    const res = await page.request.get(path);
    expect(res.status(), path).toBe(404);
    expect(res.headers()['content-type'] ?? '').not.toContain('text/html');
    expect(res.headers()['cache-control'] ?? '').not.toContain('immutable');
  }
  // a real one is immutable
  const html = await (await page.request.get('/')).text();
  const hashed = /\/_app\/[^"']+\.js/.exec(html)?.[0];
  expect(hashed).toBeTruthy();
  const ok = await page.request.get(hashed ?? '');
  expect(ok.status()).toBe(200);
  expect(ok.headers()['cache-control']).toContain('immutable');
});

test('an unknown path is a plain not-found page, not a blank screen', async ({ page }) => {
  await openShell(page, '/no/such/page');
  await expect(page.getByRole('heading', { name: 'Not found' })).toBeVisible();
});

test('the page stays quiet when the person asks for less motion', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  const ms = await page
    .locator('.floor')
    .evaluate((el) => parseFloat(getComputedStyle(el).animationDuration) * 1000);
  expect(ms).toBeLessThan(1);
});

test('signed out, the page asks only for the build and the session check', async ({ page }) => {
  const seen: string[] = [];
  page.on('response', (r) => {
    const u = new URL(r.url());
    if (u.pathname.startsWith('/api/') || u.pathname === '/events') seen.push(`${u.pathname} ${r.status()}`);
  });
  await page.goto('/');
  await expect(page.getByRole('status')).toContainText('Signed out');
  // every request went to this origin and only to the two allowed routes
  for (const line of seen) expect(line).toMatch(/^\/api\/v1\/(build 200|auth\/security 401)$/);
  expect(seen.some((s) => s.startsWith('/events'))).toBe(false);
});
