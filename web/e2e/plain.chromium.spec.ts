import { expect, test } from '@playwright/test';
import { plainPreview } from '../src/lib/plain';

// Note previews as words (FT-2010). Pure code, no page. Synthetic text.

test('markdown marks are taken out of a preview, the words stay', () => {
  const src = '## Which is which\n| Pack | Place |\n|---|:-:|\n| one | shed |\n- [ ] measure **the** wall\n> see [the page](/i/CDX-1) and `code`';
  expect(plainPreview(src)).toBe('Which is which Pack · Place one · shed ☐ measure the wall see the page and code');
});

test('plain words are left as they are', () => {
  expect(plainPreview('5 - 3 is 2, a * b, FT-12 #4')).toBe('5 - 3 is 2, a * b, FT-12 #4');
});
