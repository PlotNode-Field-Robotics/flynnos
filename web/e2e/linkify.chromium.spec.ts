import { expect, test } from '@playwright/test';
import { linkParts } from '../src/lib/linkify';

// Which pieces of record text become links (FT-1677). Pure code, no page.

const links = (s: string) => linkParts(s).filter((p) => p.id || p.href).map((p) => p.id ?? p.href);

test('ticket ids, decision ids and web addresses are found, and the text is unchanged', () => {
  const text = 'FT-12 (see F-058.2, D-90): https://example.test/a_(b)?t=FT-3. <b>[FT-4](javascript:x)</b>';
  expect(links(text)).toEqual(['FT-12', 'F-058', 'D-90', 'https://example.test/a_(b)?t=FT-3', 'FT-4']);
  expect(linkParts(text).map((p) => p.text).join('')).toBe(text);
});

test('look-alikes stay text', () => {
  expect(links('ft-12 XFT-1 PR-F-1 FT-1a file-FT-2 javascript:alert(1) ftp://example.test https://')).toEqual([]);
});
