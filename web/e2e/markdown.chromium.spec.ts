import { expect, test } from '@playwright/test';
import { blocks } from '../src/lib/markdown';

// Hostile article text must cost the reader about as much per character however
// long it is. Pure code, no page. Time for 8 times the text is compared with the
// time for the text, both on the same machine, so a slow runner changes neither
// side of the ratio: linear work is about 8 times, quadratic about 64.

const SHAPES: Record<string, (size: number) => string> = {
  'unmatched markers in one paragraph': (n) => '[`*'.repeat(n / 3),
  'unmatched markers on many lines': (n) => Array.from({ length: n / 9 }, () => '[x `y *z').join('\n'),
  // the shape that goes quadratic if the pattern bounds and the chunking are lost
  'link addresses that never close': (n) => '[a]('.repeat(n / 4),
};

/** The quickest of five runs: a pause on a busy runner only ever adds time. */
function quickest(src: string): number {
  let best = Infinity;
  for (let i = 0; i < 5; i++) {
    const start = performance.now();
    blocks(src);
    best = Math.min(best, performance.now() - start);
  }
  return best;
}

for (const [name, make] of Object.entries(SHAPES)) {
  test(`the article reader's work grows in step with the text: ${name}`, () => {
    const small = make(18_000);
    quickest(small); // warm up
    // under a millisecond the clock and the compiler are most of the figure
    const base = Math.max(quickest(small), 1);
    expect(quickest(make(8 * 18_000)) / base).toBeLessThan(24);
  });
}
