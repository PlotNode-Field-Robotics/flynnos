// A status update written with a range and no body shows the body drawn from
// the ledger (FT-1913); a typed one looks as it did. The route is mocked here
// with synthetic data.
import { expect, test } from './fixtures';
import { mockApi, newState } from './mockapi';

const NOW = Date.UTC(2027, 0, 15, 12, 0, 0);

const base = {
  at_ms: NOW - 3_600_000,
  who: { name: 'helper-a', role: 'agent' },
  health: 'on_track',
  edited: null,
  items: [],
};

const updates = [
  {
    ...base,
    id: 'SU-2',
    title: 'Lamp in',
    body: null,
    judgement: 'Going well',
    drawn: {
      sections: [
        {
          key: 'done',
          title: 'Done',
          rows: [{ id: 'FT-1', title: 'Shed lamp', lines: [{ text: 'done; gh:example-org/widgets#7', ref: 'rc-4' }] }],
          more: 2,
        },
        {
          key: 'corrections',
          title: 'Corrections',
          rows: [{ id: 'FT-2', title: '', lines: [{ text: 'voided: it no longer counts', ref: 'rc-5' }] }],
        },
      ],
    },
  },
  { ...base, id: 'SU-1', title: 'Typed by hand', body: '- **Panel** in' },
  { ...base, id: 'SU-0', title: 'Older one', body: null, drawn_left_out: true },
  { ...base, id: 'SU-00', title: 'Big one', body: null, drawn: { sections: [], cut: 'rows left out' } },
];

test.beforeEach(async ({ page }) => {
  await mockApi(page, newState({ signedIn: true }));
  await page.route('**/api/v1/changes**', (route) => route.fulfill({ json: { now_ms: NOW, window_s: 900, changes: [] } }));
  await page.route('**/api/v1/status-updates**', (route) => {
    // asked for one update alone, the server draws it
    const one = new URL(route.request().url()).searchParams.get('limit') === '1';
    const older = { ...updates[2], drawn_left_out: undefined, drawn: { sections: [], cut: 'rows left out' } };
    return route.fulfill({ json: { now_ms: NOW, total: updates.length, updates: one ? [older] : updates, next: null } });
  });
  await page.goto('/changes');
});

test('an update with no body shows what the ledger drew, with the writer’s view', async ({ page }) => {
  const u = page.getByTestId('status-update').filter({ hasText: 'Lamp in' });
  await expect(u.getByText('Going well')).toBeVisible();
  const done = u.getByRole('region', { name: 'Done' });
  await expect(done.getByRole('link', { name: /FT-1 Shed lamp/ })).toBeVisible();
  await expect(done.getByText('done; gh:example-org/widgets#7')).toBeVisible();
  await expect(done.getByText('rc-4')).toBeVisible();
  await expect(done.getByText('and 2 more')).toBeVisible();
  // a voided record is named and not linked
  const fixed = u.getByRole('region', { name: 'Corrections' });
  await expect(fixed.getByText('FT-2')).toBeVisible();
  await expect(fixed.getByRole('link')).toHaveCount(0);
});

test('what was left out is said', async ({ page }) => {
  const older = page.getByTestId('status-update').filter({ hasText: 'Older one' });
  await expect(older.getByText('only the newest updates are drawn here')).toBeVisible();
  const big = page.getByTestId('status-update').filter({ hasText: 'Big one' });
  await expect(big.getByText('Some rows are left out here')).toBeVisible();
  await expect(big.getByText('Nothing was recorded')).toHaveCount(0);
});

test('the page says how many are not drawn and draws one when asked', async ({ page }) => {
  const note = page.getByTestId('status-undrawn');
  await expect(note.getByText('1 more update is not drawn here')).toBeVisible();
  await note.getByRole('button', { name: 'SU-0', exact: true }).click();
  const older = page.getByTestId('status-update').filter({ hasText: 'Older one' });
  await expect(older.getByText('Some rows are left out here')).toBeVisible();
  await expect(note).toHaveCount(0);
});

test('a typed update looks as it did', async ({ page }) => {
  const u = page.getByTestId('status-update').filter({ hasText: 'Typed by hand' });
  await expect(u.locator('strong', { hasText: 'Panel' })).toBeVisible();
  await expect(u.getByTestId('status-drawn')).toHaveCount(0);
});
