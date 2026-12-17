import { DRAWER_BELOW, expect, openMenu, openShell, test } from './fixtures';
import { mockApi, newState } from './mockapi';

// Appearance (FT-55): theme, text size and motion are chosen on Profile
// (only there since the FT-541 audit), kept in
// this browser only, and applied before first paint on every screen. A CSP
// violation (fixtures.ts) fails any of these tests, which is how the "no
// inline script" rule is checked.

const SCREENS = ['/', '/search', '/capture', '/assets', '/more', '/security', '/profile'];
const THEME_BG: Record<string, string> = {
  'field-kit': 'rgb(14, 16, 20)',
  'amber-bbs': 'rgb(12, 8, 3)',
  'neon-tiling': 'rgb(9, 9, 18)',
};

const attr = (page: import('@playwright/test').Page, name: string) =>
  page.evaluate((n) => document.documentElement.getAttribute(n), name);
const bodyBg = (page: import('@playwright/test').Page) =>
  page.evaluate(() => getComputedStyle(document.body).backgroundColor);
const rootPx = (page: import('@playwright/test').Page) =>
  page.evaluate(() => parseFloat(getComputedStyle(document.documentElement).fontSize));

test('the default is Field Kit at the default size', async ({ page }) => {
  await openShell(page, '/profile');
  expect(await attr(page, 'data-theme')).toBe('field-kit');
  expect(await attr(page, 'data-size')).toBe('default');
  expect(await bodyBg(page)).toBe(THEME_BG['field-kit']);
  expect(await rootPx(page)).toBe(16);
  const field = page.getByRole('button', { name: /Field Kit/ });
  await expect(field).toHaveAttribute('aria-pressed', 'true');
});

test('a theme choice sticks across reload and shows on every screen', async ({ page }) => {
  // A quiet light: the browser bar then wears the theme's colour. (When
  // something needs a look, the light's own tint wins; light.spec.ts checks that.)
  const state = newState({ signedIn: true });
  (state.home.digest as { needs_flynn: unknown }).needs_flynn = { total: 0, rows: [] };
  // ...and no machine down either (the default mock has a router down)
  const health = state.home.health as { devices: unknown };
  health.devices = {
    worst: null,
    checked: 1,
    off: 0,
    targets: [{ id: 'dev-b', name: 'Synthetic panel', state: 'up', word: 'Up', important: false, seen_s_ago: 5 }],
  };
  await mockApi(page, state);
  await page.goto('/profile');
  await expect(page.getByRole('main')).toBeVisible();
  for (const [id, name] of [
    ['amber-bbs', /Amber BBS/],
    ['neon-tiling', /Neon Tiling/],
  ] as const) {
    await page.getByRole('button', { name }).click();
    await expect(page.getByRole('button', { name })).toHaveAttribute('aria-pressed', 'true');
    expect(await attr(page, 'data-theme')).toBe(id);
    expect(await bodyBg(page)).toBe(THEME_BG[id]);
    await page.reload();
    await expect(page.getByRole('main')).toBeVisible();
    expect(await attr(page, 'data-theme')).toBe(id);
    for (const path of SCREENS) {
      await page.goto(path);
      await expect(page.getByRole('main')).toBeVisible();
      expect(await attr(page, 'data-theme'), path).toBe(id);
      expect(await bodyBg(page), path).toBe(THEME_BG[id]);
    }
    await page.goto('/profile');
  }
  // the browser-bar colour follows
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#090912');
  // and it is only on this device: it is in localStorage, nothing else
  const stored = await page.evaluate(() => localStorage.getItem('flynnos.appearance'));
  expect(JSON.parse(stored ?? '{}').theme).toBe('neon-tiling');
});

test('the signed-out page wears the saved theme too', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('flynnos.appearance', JSON.stringify({ v: 1, theme: 'neon-tiling', size: 'large', motion: 'full' }));
  });
  await page.goto('/signin');
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  expect(await attr(page, 'data-theme')).toBe('neon-tiling');
  expect(await bodyBg(page)).toBe(THEME_BG['neon-tiling']);
  expect(await rootPx(page)).toBeCloseTo(18.4, 1);
});

test('text size steps scale the whole page, persist, and keep the layout whole at the largest', async ({ page }) => {
  await openShell(page, '/profile');
  const want: Record<string, number> = { small: 14.4, default: 16, large: 18.4, larger: 20.8, largest: 24 };
  for (const [id, px] of Object.entries(want)) {
    await page.locator(`[data-size-choice="${id}"]`).click();
    expect(await attr(page, 'data-size')).toBe(id);
    expect(await rootPx(page)).toBeCloseTo(px, 1);
  }
  // at the largest: reload keeps it, and no screen scrolls sideways
  await page.reload();
  expect(await attr(page, 'data-size')).toBe('largest');
  await expect(page.locator('[data-size-choice="largest"]')).toHaveAttribute('aria-pressed', 'true');
  for (const path of SCREENS) {
    await page.goto(path);
    await expect(page.getByRole('main')).toBeVisible();
    expect(await rootPx(page), path).toBe(24);
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(wide, `${path} scrolls sideways at the largest size`).toBeLessThanOrEqual(1);
  }
  // the drawer (phone) holds every place inside the screen
  const width = page.viewportSize()?.width ?? 0;
  if (width < DRAWER_BELOW) {
    const nav = await openMenu(page);
    for (const link of await nav.getByRole('link').all()) {
      const box = await link.boundingBox();
      expect(box).not.toBeNull();
      expect((box?.x ?? -1) >= 0 && (box?.x ?? 0) + (box?.width ?? 0) <= width + 1).toBe(true);
    }
  }
});

test('the appearance controls are visible, named and at least 44 px', async ({ page }) => {
  await openShell(page, '/profile');
  // 3 themes, 5 sizes, 2 motion settings, each its own section on Profile
  const buttons = [];
  for (const [name, n] of [
    ['Theme', 3],
    ['Text size', 5],
    ['Motion', 2],
  ] as const) {
    const section = page.getByRole('region', { name });
    await expect(section).toBeVisible();
    const own = await section.getByRole('button').all();
    expect(own.length, name).toBe(n);
    buttons.push(...own);
  }
  for (const b of buttons) {
    await b.scrollIntoViewIfNeeded();
    await expect(b).toBeVisible();
    const box = await b.boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
    expect(box?.width ?? 0).toBeGreaterThanOrEqual(44);
    expect((await b.innerText()).trim().length).toBeGreaterThan(0);
  }
});

test('the saved look is on the page before the app starts (no flash)', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('flynnos.appearance', JSON.stringify({ v: 1, theme: 'amber-bbs', size: 'larger', motion: 'full' }));
    // what <html> says when the body is first created and, where the browser
    // reports one, at the first paint. Paint entries alone are not enough:
    // WebKit reports none for a page with nothing to paint (the app's script
    // is blocked below), so the poll would time out there.
    const w = window as unknown as { __atPaint?: string };
    const note = () => {
      if (w.__atPaint === undefined) {
        w.__atPaint = `${document.documentElement.getAttribute('data-theme')}/${document.documentElement.getAttribute('data-size')}`;
      }
    };
    // <head> scripts run before the body exists: this fires on its creation
    const mo = new MutationObserver(() => {
      if (document.body) {
        note();
        mo.disconnect();
      }
    });
    mo.observe(document, { childList: true, subtree: true });
    if (PerformanceObserver.supportedEntryTypes?.includes('paint')) {
      new PerformanceObserver((list) => {
        if (list.getEntries().length > 0) note();
      }).observe({ type: 'paint', buffered: true });
    }
  });
  // the app's own script never runs: only public/theme-init.js can have set it
  await page.route('**/_app/*.js', (route) => route.abort());
  await page.goto('/');
  await expect.poll(() => page.evaluate(() => (window as unknown as { __atPaint?: string }).__atPaint)).toBe('amber-bbs/larger');
  expect(await bodyBg(page)).toBe(THEME_BG['amber-bbs']);
});

test.describe('a bad stored value falls back to the default, whatever the device says', () => {
  test.use({ colorScheme: 'light' });

  test('unknown theme, size or motion become Field Kit, default and full', async ({ page }) => {
    await page.addInitScript(() => {
      localStorage.setItem('flynnos.appearance', JSON.stringify({ v: 1, theme: 'no-such-theme', size: 'huge', motion: 'sideways' }));
    });
    await openShell(page, '/profile');
    expect(await attr(page, 'data-theme')).toBe('field-kit');
    expect(await attr(page, 'data-size')).toBe('default');
    expect(await bodyBg(page)).toBe(THEME_BG['field-kit']);
    await expect(page.getByRole('button', { name: /Field Kit/ })).toHaveAttribute('aria-pressed', 'true');
  });

  test('unreadable storage text is Field Kit too', async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('flynnos.appearance', '{not json'));
    await openShell(page, '/profile');
    expect(await attr(page, 'data-theme')).toBe('field-kit');
  });
});

test.describe('first visit follows the device, once', () => {
  test.use({ colorScheme: 'light', reducedMotion: 'reduce' });

  test('the theme is Field Kit whatever the scheme, motion starts from the device once, then the saved choice wins', async ({ page }) => {
    await openShell(page, '/profile');
    expect(await attr(page, 'data-theme')).toBe('field-kit');
    expect(await attr(page, 'data-motion')).toBe('reduced');
    // saved at once, so a later change of the device setting does not flip it
    const stored = JSON.parse((await page.evaluate(() => localStorage.getItem('flynnos.appearance'))) ?? '{}');
    expect(stored.motion).toBe('reduced');
    await page.emulateMedia({ colorScheme: 'dark', reducedMotion: 'no-preference' });
    await page.reload();
    await expect(page.getByRole('main')).toBeVisible();
    expect(await attr(page, 'data-theme')).toBe('field-kit');
    expect(await attr(page, 'data-motion')).toBe('reduced');
    // and the person can choose full motion on a device that asks for less
    await page.locator('[data-motion-choice="full"]').click();
    expect(await attr(page, 'data-motion')).toBe('full');
    await page.reload();
    expect(await attr(page, 'data-motion')).toBe('full');
  });
});
