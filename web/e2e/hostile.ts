import type { Locator, Page } from '@playwright/test';
import { expect } from './fixtures';

// Synthetic files for the in-page file viewer (FT-2010), and what must hold
// once one is open.

/** Markdown that tries to become markup. */
export const HOSTILE_MD = [
  '# Synthetic heading',
  '<script>window.__pwned = 1</script>',
  '<img src=x onerror="window.__pwned = 2">',
  '[script link](javascript:window.__pwned=3)',
  '[data link](data:text/html,<script>parent.__pwned=4</script>)',
  '<div onclick="window.__pwned = 5"><b>raw bold</b></div>',
  '<svg onload="window.__pwned = 6"><circle r="4"/></svg>',
  '![remote picture](https://example.test/a.png)',
  '[safe link](https://example.test/page)',
].join('\n\n');

/** Long unbroken text, a long code line and a wide table. */
export const WIDE_MD = [
  'x'.repeat(600),
  '```',
  'y'.repeat(600),
  '```',
  `| ${Array.from({ length: 30 }, (_, i) => `column${i}`).join(' | ')} |`,
  `|${' --- |'.repeat(30)}`,
  `| ${Array.from({ length: 30 }, (_, i) => `value${i}`).join(' | ')} |`,
  'end of the wide file',
].join('\n');

/** HOSTILE_MD is open in `view`: drawn as Markdown, and all of it inert. */
export async function expectInert(page: Page, view: Locator) {
  // the Markdown reader is the one at work
  await expect(view.getByRole('heading', { name: 'Synthetic heading' })).toBeVisible();
  // raw markup is on screen as characters
  for (const words of [
    '<script>window.__pwned = 1</script>',
    '<img src=x onerror="window.__pwned = 2">',
    '<div onclick="window.__pwned = 5"><b>raw bold</b></div>',
    '<svg onload="window.__pwned = 6"><circle r="4"/></svg>',
    'script link',
    'data link',
  ]) {
    await expect(view).toContainText(words);
  }
  await expect(view.locator('script, img, svg, iframe, object, embed, b')).toHaveCount(0);
  const handlers = await view.evaluate((root) =>
    [root, ...root.querySelectorAll('*')].flatMap((el) => [...el.attributes].filter((a) => a.name.startsWith('on')).map((a) => `${el.tagName} ${a.name}`)),
  );
  expect(handlers).toEqual([]);
  // only the two https addresses are links: no javascript: or data: one
  const hrefs = await view.locator('a').evaluateAll((as) => as.map((a) => a.getAttribute('href')));
  expect(hrefs.sort()).toEqual(['https://example.test/a.png', 'https://example.test/page']);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
}

/** Neither the view nor anything around it is wider than its room. */
export async function noOverflowAround(page: Page, view: Locator) {
  const box = await view.boundingBox();
  expect(box!.x + box!.width).toBeLessThanOrEqual(page.viewportSize()!.width + 1);
  const wide = await view.evaluate((el) => {
    const out: string[] = [];
    for (let a = el.parentElement; a; a = a.parentElement) {
      if (a.clientWidth && a.scrollWidth > a.clientWidth + 1) out.push(`${a.tagName}.${a.className} ${a.scrollWidth} > ${a.clientWidth}`);
    }
    return out;
  });
  expect(wide).toEqual([]);
}
