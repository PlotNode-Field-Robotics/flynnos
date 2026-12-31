import { test as base, expect, type Locator, type Page } from '@playwright/test';
import { mockApi, newState, type MockState } from './mockapi';

// Every test runs with a CSP-violation recorder. A violation of the page rules
// is a crash-class failure (F-065.6, RL-44): the test fails at the end of the
// run even if its own checks passed. Axe and screenshots are report-only.
export const test = base.extend<{ csp: string[]; loops: string[]; bootSeen: boolean }>({
  // The boot screen (FT-52) covers the page for at least 1.8 s on a tab's first
  // load. Every test but the boot screen's own starts as if it had been seen.
  bootSeen: [true, { option: true }],
  page: async ({ page, bootSeen }, use) => {
    if (bootSeen) await page.addInitScript(() => sessionStorage.setItem('flynnos-boot-seen', '1'));
    await use(page);
  },
  csp: [
    async ({ page }, use) => {
      const seen: string[] = [];
      let axeRunning = false;
      await page.exposeFunction('__setAxe', (on: boolean) => (axeRunning = on));
      await page.exposeFunction('__reportCsp', (what: string) => seen.push(what));
      await page.addInitScript(() => {
        document.addEventListener('securitypolicyviolation', (e) => {
          const w = window as unknown as {
            __reportCsp: (s: string) => void;
            __axeRunning?: boolean;
          };
          // The one exception: axe-core adds an inline <style> element while
          // it runs (WebKit refuses it). report.spec.ts sets __axeRunning
          // around analyze() only; a blocked inline style at any other time,
          // or any other kind of violation, still counts.
          const inline = !e.blockedURI || e.blockedURI === 'inline';
          if (w.__axeRunning && e.violatedDirective === 'style-src-elem' && inline) return;
          w.__reportCsp(`${e.violatedDirective} blocked ${e.blockedURI || 'inline'}`);
        });
      });
      // the browser also logs a refusal to the console
      page.on('console', (m) => {
        if (!/Content Security Policy|Refused to/i.test(m.text())) return;
        // the console twin of the axe exception above (same moment, same kind)
        if (axeRunning && /apply a stylesheet/.test(m.text())) return;
        seen.push(`console: ${m.text()}`);
      });
      await use(seen);
      expect(seen, 'securitypolicyviolation events').toEqual([]);
    },
    { auto: true },
  ],
  // An effect that runs itself until Svelte stops it fails any test it shows
  // up in, whatever that test was checking (FT-2010).
  loops: [
    async ({ page }, use) => {
      const seen: string[] = [];
      const note = (text: string) => {
        if (text.includes('effect_update_depth_exceeded')) seen.push(text);
      };
      page.on('pageerror', (e) => note(e.message));
      page.on('console', (m) => note(m.text()));
      await use(seen);
      expect(seen, 'effect loops').toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };

/**
 * Type into an item search box and pick the best match with Enter, once that
 * match is drawn. The box searches the copy of the list on this device: with
 * the list still on its way there is no match, and Enter does nothing.
 */
export async function pickByEnter(box: Locator, words: string) {
  await box.fill(words);
  const best = box.page().getByRole('list', { name: 'Matches' }).getByRole('button').first();
  await expect(best).toContainText(words, { ignoreCase: true });
  await box.press('Enter');
}

/**
 * Go to the app as a signed-in person: the auth API is mocked (mockapi.ts) and
 * says "signed in". Returns the mock's state.
 */
export async function openShell(page: Page, path = '/', over: Partial<MockState> = {}) {
  const state = await mockApi(page, newState({ signedIn: true, ...over }));
  await page.goto(path);
  await expect(page.getByRole('main')).toBeVisible();
  return state;
}

/** Below this width the side menu is a drawer behind the top bar's menu button (lib/shell.svelte.ts). */
export const DRAWER_BELOW = 870;

/**
 * The side menu, ready to use: on a big screen the docked one; on a phone the
 * drawer, opened with the top bar's menu button.
 */
export async function openMenu(page: Page) {
  if ((page.viewportSize()?.width ?? 0) < DRAWER_BELOW) {
    await page.getByRole('button', { name: 'Open menu' }).click();
    const dialog = page.getByRole('dialog', { name: 'Menu' });
    const nav = dialog.getByRole('navigation', { name: 'Main', exact: true });
    await expect(nav).toBeVisible();
    // the drawer slides in: measure it where it stops
    await dialog.evaluate((el) => Promise.all(el.getAnimations().map((a) => a.finished)));
    return nav;
  }
  const nav = page.getByRole('navigation', { name: 'Main', exact: true });
  await expect(nav).toBeVisible();
  return nav;
}
