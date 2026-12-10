import { expect, test } from '@playwright/test';
import { OLD_MS, deriveLight, lightWords, tabTitle, type LightInput } from '../src/lib/lightState';

// The pure core of Light as status (RL-16): what each state needs, with no
// browser. (The web app has no unit test runner, so these run as Playwright
// tests that never open a page.) All data is synthetic.

const NOW = 1_000_000_000;

const health = (over: { arcade?: string; devices?: string[] } = {}) =>
  ({
    at_ms: 1,
    arcade: { state: over.arcade ?? 'up', why: [] },
    portal: { server: 's', web: null, ledger_head: 1 },
    devices: {
      worst: null,
      checked: 0,
      off: 0,
      targets: (over.devices ?? []).map((state, i) => ({ id: `d${i}`, name: `D${i}`, state, word: state, important: false })),
    },
  }) as unknown as NonNullable<LightInput['health']>;

const digest = (waiting = 0) =>
  ({ needs_flynn: { total: waiting, rows: [] }, open_loops: { total: 0, rows: [] }, mode: 'mark', changed_total: 0 }) as unknown as NonNullable<
    LightInput['digest']
  >;

const input = (over: Partial<LightInput> = {}): LightInput => ({
  health: health(),
  digest: digest(),
  failed: false,
  okAt: NOW - 1000,
  now: NOW,
  ...over,
});

test('both answers fresh and ARCADE up: ok', () => {
  const l = deriveLight(input());
  expect(l).toMatchObject({ state: 'ok', count: 0, old: false });
  expect(lightWords(l)).toBe('All quiet');
  expect(tabTitle(l)).toBe('FlynnOS');
});

test('waiting questions, ARCADE needing a look and devices down add up to needs', () => {
  const l = deriveLight(input({ health: health({ arcade: 'needs', devices: ['down', 'key_failed', 'up'] }), digest: digest(2) }));
  expect(l).toMatchObject({ state: 'needs', count: 5, waiting: 2, devicesDown: 2, arcadeNeeds: true });
  expect(lightWords(l)).toBe('5 need a look');
  expect(tabTitle(l)).toBe('(5) FlynnOS');
  expect(lightWords(deriveLight(input({ digest: digest(1) })))).toBe('1 needs a look');
});

test('stale: an old ARCADE or device reading, and nothing else needing a look', () => {
  expect(deriveLight(input({ health: health({ arcade: 'stale' }) })).state).toBe('stale');
  expect(deriveLight(input({ health: health({ devices: ['stale'] }) })).state).toBe('stale');
  expect(deriveLight(input({ health: health({ devices: ['updating'] }) })).state).toBe('stale');
  const l = deriveLight(input({ health: health({ arcade: 'stale' }) }));
  expect(lightWords(l)).toBe('Readings are old');
  expect(tabTitle(l)).toBe('FlynnOS (old readings)');
});

test('a failed ask with a digest and health already in hand is stale, never quiet', () => {
  const l = deriveLight(input({ failed: true }));
  expect(l).toMatchObject({ state: 'stale', old: true });
});

test('an answer older than the limit is stale; right at the limit it is not', () => {
  expect(deriveLight(input({ okAt: NOW - OLD_MS - 1 })).state).toBe('stale');
  expect(deriveLight(input({ okAt: NOW - OLD_MS })).state).toBe('ok');
});

test('needs outranks stale: a failed ask keeps the count but marks it old', () => {
  const l = deriveLight(input({ failed: true, digest: digest(3) }));
  expect(l).toMatchObject({ state: 'needs', count: 3, old: true });
});

test('null health with a digest present: never ok', () => {
  expect(deriveLight(input({ health: null })).state).toBe('unknown');
  // what the digest says is still counted
  expect(deriveLight(input({ health: null, digest: digest(1) })).state).toBe('needs');
  // and a failed ask on top of it is stale
  expect(deriveLight(input({ health: null, failed: true })).state).toBe('stale');
});

test('null digest with health present: never ok', () => {
  expect(deriveLight(input({ digest: null })).state).toBe('unknown');
});

test('unknown: no answers at all, or ARCADE with no readings', () => {
  const none = deriveLight(input({ health: null, digest: null, okAt: null }));
  expect(none).toMatchObject({ state: 'unknown', count: 0 });
  expect(lightWords(none)).toBe('No readings yet');
  expect(tabTitle(none)).toBe('FlynnOS');
  expect(deriveLight(input({ health: health({ arcade: 'unknown' }) })).state).toBe('unknown');
});
