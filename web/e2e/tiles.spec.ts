import { expect, openShell, test } from './fixtures';

// The Home tiles against a mocked /api/v1/tiles. All values are synthetic.

const base = {
  source: 'home_assistant',
  provenance: 'outside',
  now_ms: 1_760_000_000_000,
};

/** Home widgets are off until chosen; this turns some on for the test, as More does. */
const turnOn = (page: import('@playwright/test').Page, ids: string[]) =>
  page.addInitScript((on) => localStorage.setItem('flynnos.widgets', JSON.stringify({ v: 1, on })), ids);

const entities = (status: 'ok' | 'stale') => [
  { id: 'sensor.battery', label: 'Battery', status, state: '84', unit: '%', changed_ms: 1 },
  { id: 'sensor.solar', label: 'Solar', status: 'unavailable', state: null, unit: null, changed_ms: null },
];

test('nothing is shown until tiles are set up, and it says so', async ({ page }) => {
  await turnOn(page, ['power']);
  await openShell(page);
  await expect(page.getByText('No Home Assistant tiles are set up.')).toBeVisible();
  await expect(page.locator('[data-ha-tile]')).toHaveCount(0);
});

test('a fresh tile shows the real value and says the data is outside', async ({ page }) => {
  await turnOn(page, ['power']);
  await openShell(page, '/', {
    tiles: {
      ...base,
      configured: true,
      link: 'up',
      heard_ms: base.now_ms,
      tiles: [{ id: 'power', label: 'Power', state: 'fresh', age_s: null, entities: entities('ok') }],
    },
  });
  const tile = page.locator('[data-ha-tile="power"]');
  await expect(tile).toHaveAttribute('data-state', 'fresh');
  await expect(tile).toContainText('Battery');
  await expect(tile).toContainText('84');
  await expect(tile).toContainText('%');
  // Home Assistant said unavailable: said so, no number
  await expect(tile).toContainText('Unavailable');
  await expect(page.getByText('Outside data from Home Assistant.')).toBeVisible();
});

test('a stale tile is grey, says how old, and keeps its last value', async ({ page }) => {
  await turnOn(page, ['power']);
  await openShell(page, '/', {
    tiles: {
      ...base,
      configured: true,
      link: 'down',
      heard_ms: base.now_ms - 600_000,
      tiles: [{ id: 'power', label: 'Power', state: 'stale', age_s: 600, entities: entities('stale') }],
    },
  });
  const tile = page.locator('[data-ha-tile="power"]');
  await expect(tile).toHaveAttribute('data-state', 'stale');
  await expect(tile).toContainText('Last heard 10 min ago');
  await expect(tile).toContainText('Old.');
  await expect(page.locator('[data-link="down"]')).toContainText('not answering');
});

test('a tile with no value says unknown, never a number', async ({ page }) => {
  await turnOn(page, ['ha:gen']);
  await openShell(page, '/', {
    tiles: {
      ...base,
      configured: true,
      link: 'connecting',
      heard_ms: null,
      tiles: [
        {
          id: 'gen',
          label: 'Generator',
          state: 'unknown',
          age_s: null,
          entities: [
            { id: 'binary_sensor.gen', label: 'Running', status: 'unknown', state: null, unit: null, changed_ms: null },
          ],
        },
      ],
    },
  });
  const tile = page.locator('[data-ha-tile="gen"]');
  await expect(tile).toHaveAttribute('data-state', 'unknown');
  await expect(tile).toContainText('Unknown');
  await expect(tile).toContainText('No value yet');
});

test('when the server cannot be asked there is a way to try again', async ({ page }) => {
  await turnOn(page, ['power']);
  await openShell(page, '/', { tilesStatus: 503, tiles: { error: 'down' } });
  const again = page.getByRole('button', { name: 'Try again' });
  await expect(again).toBeVisible();
  const box = await again.boundingBox();
  expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
});
