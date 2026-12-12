import AxeBuilder from '@axe-core/playwright';
import { mkdirSync } from 'node:fs';
import type { Page } from '@playwright/test';
import { openShell, test } from './fixtures';

// Report-only (F-040): accessibility findings and screenshots are attached to
// the run for people to read. Nothing here asserts, so nothing here can fail a
// run; a CSP violation still fails it through the shared fixture.
const VIEWS = [
  ['home', '/'],
  ['search', '/search'],
  ['capture', '/capture'],
  ['assets', '/assets'],
  ['more', '/more'],
  ['security', '/security'],
  ['changes', '/changes'],
  ['categories', '/categories'],
  ['profile', '/profile'],
  ['settings', '/settings'],
] as const;

/**
 * Run one of the test tools (axe, a screenshot) with the CSP recorder told to
 * let through the inline <style> the tool itself adds to the page (axe-core
 * does, and Playwright's screenshot does to freeze animations; WebKit refuses
 * both). Only that one kind of event, only while the tool runs (fixtures.ts);
 * everything the app does is still checked.
 */
async function tool<T>(page: Page, run: () => Promise<T>): Promise<T> {
  const set = (on: boolean) =>
    page.evaluate((v) => {
      const w = window as unknown as { __axeRunning: boolean; __setAxe: (b: boolean) => void };
      w.__axeRunning = v;
      w.__setAxe(v);
    }, on);
  await set(true);
  try {
    return await run();
  } finally {
    await set(false);
  }
}

test('axe findings and screenshots of every view (report only)', async ({ page }, info) => {
  mkdirSync('e2e-report/screens', { recursive: true });
  await page.goto('/');
  await tool(page, () => page.screenshot({ path: `e2e-report/screens/${info.project.name}-signin.png` }));
  await openShell(page);
  for (const [name, path] of VIEWS) {
    await page.goto(path);
    await page.getByRole('main').waitFor();
    await tool(page, () => page.screenshot({ path: `e2e-report/screens/${info.project.name}-${name}.png` }));
    const results = await tool(page, () => new AxeBuilder({ page }).analyze());
    await info.attach(`axe-${name}`, {
      body: JSON.stringify(
        results.violations.map((v) => ({
          id: v.id,
          impact: v.impact,
          help: v.help,
          nodes: v.nodes.length,
        })),
        null,
        2,
      ),
      contentType: 'application/json',
    });
    if (results.violations.length) {
      console.log(`axe ${info.project.name} ${name}: ${results.violations.map((v) => v.id).join(', ')}`);
    }
  }
});
