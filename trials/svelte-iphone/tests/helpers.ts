import type { Page } from "@playwright/test";

export type Watch = { violations: string[]; consoleErrors: string[] };

/** Record every securitypolicyviolation event (in the page, from the very first script) and every console error. */
export async function watch(page: Page): Promise<Watch> {
  const w: Watch = { violations: [], consoleErrors: [] };
  await page.addInitScript(() => {
    const store: string[] = [];
    (window as unknown as { __csp: string[] }).__csp = store;
    document.addEventListener("securitypolicyviolation", (e) => {
      store.push(`${e.violatedDirective} ${e.blockedURI} ${e.sourceFile}:${e.lineNumber}`);
    });
  });
  page.on("console", (m) => {
    if (m.type() === "error") w.consoleErrors.push(m.text());
  });
  page.on("pageerror", (e) => w.consoleErrors.push(`pageerror: ${e.message}`));
  return w;
}

export async function collectViolations(page: Page, w: Watch): Promise<void> {
  const seen = await page.evaluate(() => (window as unknown as { __csp?: string[] }).__csp ?? []);
  w.violations.push(...seen);
}
