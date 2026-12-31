import { expect, test } from '@playwright/test';
import { MAX_PICTURE, MAX_TEXT, viewKind } from '../src/lib/looseKind';

// What a loose file opens as (FT-2010): a pure rule, tried without a page.

test('each type opens as the safe thing, or not at all', () => {
  expect(viewKind('image/png', 'a.png', 10)).toBe('picture');
  expect(viewKind('image/png', 'a.png', MAX_PICTURE + 1)).toBeNull();
  expect(viewKind('application/pdf', 'a.pdf', 10)).toBe('pdf');
  expect(viewKind('text/plain', 'a.MD', 10)).toBe('markdown');
  for (const n of ['a.csv', 'a.json', 'a.log', 'a.html', 'a.svg']) expect(viewKind('text/plain', n, 10)).toBe('text');
  expect(viewKind('application/octet-stream', 'colour.log', 10)).toBe('text');
  expect(viewKind('text/plain', 'a.txt', MAX_TEXT + 1)).toBeNull();
  for (const [mime, n] of [['application/octet-stream', 'a.bin'], ['application/zip', 'a.zip'], ['image/heic', 'a.heic'], ['video/mp4', 'a.mp4'], ['audio/mpeg', 'a.mp3']] as const) {
    expect(viewKind(mime, n, 10)).toBeNull();
  }
});
