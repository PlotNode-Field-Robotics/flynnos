import { expect, test } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { MAX_LABEL_CHARS, cleanLabel, followAllowed, nameOf, parseShow } from '../src/lib/followAllowed';

// The pure core of "Show me" (FT-283): which paths a show may put on a tab,
// checked in the browser as the server checks them (show.rs). Both sides run
// the same case table, so a path one side allows and the other refuses fails
// here or in show_tests.rs. (The web app has no unit test runner, so these run
// as Playwright tests that never open a page.) All data is synthetic.

interface Cases {
  allowed: string[];
  refused: string[];
}

const cases = JSON.parse(
  readFileSync(new URL('../../crates/flynnos-portal-api/src/show_cases.json', import.meta.url), 'utf8'),
) as Cases;

test('the shared case table is there and not empty', () => {
  expect(cases.allowed.length).toBeGreaterThan(10);
  expect(cases.refused.length).toBeGreaterThan(50);
  expect(new Set([...cases.allowed, ...cases.refused]).size).toBe(cases.allowed.length + cases.refused.length);
});

test('every allowed path is allowed in the browser too', () => {
  const refusedHere = cases.allowed.filter((p) => !followAllowed(p));
  expect(refusedHere).toEqual([]);
});

test('every refused path is refused in the browser too', () => {
  const allowedHere = cases.refused.filter((p) => followAllowed(p));
  expect(allowedHere).toEqual([]);
});

test('only a string is a path', () => {
  for (const v of [null, undefined, 1, true, {}, ['/']]) expect(followAllowed(v)).toBe(false);
});

test('labels are plain, short and honest (as show::clean_label)', () => {
  expect(cleanLabel('')).toBe('');
  expect(cleanLabel(undefined)).toBe('');
  expect(cleanLabel(42)).toBe('');
  expect(cleanLabel('  Pump\tA\n\n history  ')).toBe('Pump A history');
  // control characters are dropped, not turned into spaces
  expect(cleanLabel('Pu\u0000mp\u0007 A\u001b[31m')).toBe('Pump A[31m');
  // bidi overrides and invisible characters are dropped
  expect(cleanLabel('\u202eevil\u202c txt')).toBe('evil txt');
  expect(cleanLabel('a\u200bb\ufeffc\u2066d')).toBe('abcd');
  // markup stays text: the page shows it as text, never as HTML
  expect(cleanLabel('<b>Pump</b>')).toBe('<b>Pump</b>');
  // cut by characters, not UTF-16 units, and never ending in a space
  expect(Array.from(cleanLabel('\u00e9'.repeat(200))).length).toBe(MAX_LABEL_CHARS);
  expect(Array.from(cleanLabel('\u{1F33F}'.repeat(200))).length).toBe(MAX_LABEL_CHARS);
  expect(cleanLabel(`${'x'.repeat(MAX_LABEL_CHARS - 1)} y`)).toBe('x'.repeat(MAX_LABEL_CHARS - 1));
  expect(cleanLabel('\u0085\u00a0\u3000')).toBe('');
});

test('a show event is acted on only when it is whole and allowed', () => {
  expect(parseShow({ path: '/i/FT-1', label: ' Pump  A ', seq: 7 })).toEqual({ path: '/i/FT-1', label: 'Pump A', seq: 7 });
  // the label may be missing; the marker then names the page
  expect(parseShow({ path: '/github', seq: 0 })).toEqual({ path: '/github', label: '', seq: 0 });
  for (const garbage of [
    null,
    undefined,
    'show',
    42,
    [],
    {},
    { path: '/github' },
    { path: '/github', seq: '7' },
    { path: '/github', seq: -1 },
    { path: '/github', seq: 1.5 },
    { path: '/github', seq: Number.NaN },
    { path: '/github', seq: 2 ** 60 },
    { path: '/approve/pl-3', label: 'Approve', seq: 8 },
    { path: '/security', seq: 9 },
    { path: 'https://evil.example/', seq: 10 },
    { path: '/views?sheet=install', seq: 11 },
    { path: 7, seq: 12 },
  ])
    expect(parseShow(garbage), JSON.stringify(garbage) ?? String(garbage)).toBeNull();
});

test('a page with no label is named for the marker', () => {
  expect(nameOf('/')).toBe('Home');
  expect(nameOf('/i/FT-1')).toBe('FT-1');
  expect(nameOf('/views?kind=task')).toBe('Views');
  expect(nameOf('/github')).toBe('GitHub');
  expect(nameOf('/search')).toBe('Search');
  expect(nameOf('/assets')).toBe('Assets');
});
