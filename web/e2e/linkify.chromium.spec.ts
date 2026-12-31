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

test('an address that could read as another site stays text', () => {
  const texts = [
    'https://example.test@other.test/a',
    'http://name:word@other.test',
    'https://example.test/\u202Egpj.exe',
    'https://exam\u200Bple.test/a',
    'https://example.test\uFEFFother',
    `https://example.test/${'a'.repeat(3000)}`,
  ];
  for (const t of texts) expect(links(t), JSON.stringify(t.slice(0, 60))).toEqual([]);
  // an @ after the host is only part of the path
  expect(links('https://example.test/@name?to=a@b')).toEqual(['https://example.test/@name?to=a@b']);
});

test('an address links only when the site it shows is where it goes', () => {
  const texts = [
    'https:///good.test@evil.test',
    'https://\\good.test@evil.test',
    'https://good.test\\@evil.test',
    'https://good.test%2f@evil.test',
    'https://@evil.test',
    'https:///evil.test/x',
    'https://ex\u00E4mple.test/a',
    'https://%65xample.test/',
  ];
  for (const t of texts) expect(links(t), JSON.stringify(t)).toEqual([]);
  for (const t of ['HTTPS://Example.test/x', 'https://example.test/a?b=c@d#e@f', 'http://example.test:8080/', 'https://xn--exmple-cua.test/a'])
    expect(links(t), t).toEqual([t]);
});

test('the address of a link form that was not read as a link stays text (FT-2010)', () => {
  expect(links('[g [h]](https://example.test/nested) and (https://example.test/plain)')).toEqual(['https://example.test/plain']);
});

test('a large hostile text is cut up quickly', () => {
  const many = `https://example.test/${')'.repeat(1900)} `.repeat(100);
  const one = `https://example.test/${')'.repeat(200_000)}`;
  const start = Date.now();
  expect(links(many)).toHaveLength(100);
  expect(links(one)).toEqual(['https://example.test/']);
  expect(Date.now() - start).toBeLessThan(1000);
});
