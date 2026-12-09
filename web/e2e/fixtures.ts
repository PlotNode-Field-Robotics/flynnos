import { test as base, expect, type Page } from '@playwright/test';

// Every test runs with a CSP-violation recorder. A violation of the page rules
// is a crash-class failure (F-065.6, RL-44): the test fails at the end of the
// run even if its own checks passed. Axe and screenshots are report-only.
export const test = base.extend<{ csp: string[] }>({
  csp: [
    async ({ page }, use) => {
      const seen: string[] = [];
      await page.exposeFunction('__reportCsp', (what: string) => seen.push(what));
      await page.addInitScript(() => {
        document.addEventListener('securitypolicyviolation', (e) => {
          const w = window as unknown as { __reportCsp: (s: string) => void };
          w.__reportCsp(`${e.violatedDirective} blocked ${e.blockedURI || 'inline'}`);
        });
      });
      // the browser also logs a refusal to the console
      page.on('console', (m) => {
        if (/Content Security Policy|Refused to/i.test(m.text())) seen.push(`console: ${m.text()}`);
      });
      await use(seen);
      expect(seen, 'securitypolicyviolation events').toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };

/** Go to the app and open the empty shell past the sign-in screen. */
export async function openShell(page: Page, path = '/') {
  await page.goto(path);
  await page.getByRole('button', { name: 'Open the empty shell' }).click();
  await expect(page.getByRole('main')).toBeVisible();
}
