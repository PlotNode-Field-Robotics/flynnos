import { expect, type Page } from "@playwright/test";

export type Watch = { violations: string[]; consoleErrors: string[] };

/**
 * Record every securitypolicyviolation event and every console error, as they happen.
 * The page listener is added with addInitScript, so it covers every navigation and reload
 * and runs before any app script; each event is pushed to Node at once through an exposed
 * function, so nothing is lost when the page unloads. Violations from the PDF.js worker
 * do not fire on `document`, so they are caught as console errors (which Playwright
 * reports for workers too).
 */
export async function watch(page: Page): Promise<Watch> {
  const w: Watch = { violations: [], consoleErrors: [] };
  await page.exposeFunction("__reportCsp", (msg: string) => {
    w.violations.push(msg);
  });
  await page.addInitScript(() => {
    const report = (window as unknown as { __reportCsp: (m: string) => void }).__reportCsp;
    document.addEventListener("securitypolicyviolation", (e) => {
      report(`${e.violatedDirective} ${e.blockedURI} ${e.sourceFile}:${e.lineNumber}`);
    });
  });
  page.on("console", (m) => {
    if (m.type() === "error") w.consoleErrors.push(m.text());
  });
  page.on("pageerror", (e) => w.consoleErrors.push(`pageerror: ${e.message}`));
  page.on("requestfailed", (r) => {
    // A CSP-blocked fetch shows up as a failed request; report it with its URL.
    // Requests the page itself cancelled (navigation, destroyed PDF task) are not failures.
    if (/abort|cancel/i.test(r.failure()?.errorText ?? "")) return;
    w.consoleErrors.push(`request failed: ${r.url()} ${r.failure()?.errorText ?? ""}`);
  });
  return w;
}

/** Call after every step: zero CSP violations and zero console errors so far. */
export async function clean(w: Watch, step: string): Promise<void> {
  expect(w.violations, `CSP violations after: ${step}`).toEqual([]);
  expect(w.consoleErrors, `console errors after: ${step}`).toEqual([]);
}
