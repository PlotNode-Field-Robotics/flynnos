import AxeBuilder from '@axe-core/playwright';
import { mkdirSync } from 'node:fs';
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
] as const;

test('axe findings and screenshots of every view (report only)', async ({ page }, info) => {
  mkdirSync('e2e-report/screens', { recursive: true });
  await page.goto('/');
  await page.screenshot({ path: `e2e-report/screens/${info.project.name}-signin.png` });
  await openShell(page);
  for (const [name, path] of VIEWS) {
    await page.goto(path);
    await page.getByRole('button', { name: 'Open the empty shell' }).click();
    await page.getByRole('main').waitFor();
    await page.screenshot({ path: `e2e-report/screens/${info.project.name}-${name}.png` });
    const results = await new AxeBuilder({ page }).analyze();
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
