// Codex C8 (FT-1035): the phone bar and adding a photo from the phone.
// Synthetic data only.
import { expect, test } from './fixtures';
import { mockApi, newState, type MockState } from './mockapi';

const JPEG = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0, 16, 0x4a, 0x46, 0x49, 0x46, 0, 1, 0xff, 0xd9]);

const T0 = Date.UTC(2026, 11, 1, 12, 0, 0);
const detail = {
  id: 'CDX-7',
  kind: 'article',
  v: 'v:4',
  title: 'Synthetic pump',
  created: T0,
  updated: T0,
  closed: null,
  provenance: { by: 'desk-a', prov: 'agent' },
  fields: [],
  parent: null,
  children: [],
  links: [],
  history: [],
  article: {
    type: 'equipment',
    area: 'water.synthetic',
    why: null,
    body: ['## Front', '', 'The front panel.', '', '## Back', '', 'The back panel.'].join('\n'),
    notes: null,
    tags: [],
    need: [],
    applies: {},
    claims: [{ text: 'Runs at 12 V', mark: 'source-says', applies: {}, source: 'synthetic manual', at: null }],
    pinned: false,
    favorite: false,
    label: null,
    files: [],
    current: 4,
    versions: [{ v: 4, t: T0, by: 'desk-a', prov: 'agent', what: 'created', fields: [] }],
  },
};

async function open(page: Parameters<typeof mockApi>[0], answer: (ops: Record<string, unknown>[]) => { status: number; body: unknown }, over: Partial<MockState> = {}) {
  const sent: Record<string, unknown>[] = [];
  const uploads: string[] = [];
  const state = await mockApi(page, newState({ signedIn: true, detail: { 'CDX-7': detail } as unknown as MockState['detail'], ...over }));
  await page.route('**/api/v1/upload', async (r) => {
    const name = decodeURIComponent(r.request().headers()['x-flynn-filename'] ?? '');
    uploads.push(name);
    await r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ ok: true, blob: `blob:sha256:${'cd'.repeat(32)}`, size: 14, mime: 'image/jpeg', filename: name }) });
  });
  await page.route('**/api/v1/command', async (r) => {
    const env = r.request().postDataJSON() as Record<string, unknown>;
    sent.push(env);
    if (env.mode === 'plan') {
      const a = answer(env.ops as Record<string, unknown>[]);
      return r.fulfill({ status: a.status, contentType: 'application/json', body: JSON.stringify(a.body) });
    }
    await r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ receipt: 'rc-1' }) });
  });
  await page.goto('/i/CDX-7');
  await expect(page.getByTestId('article')).toBeVisible();
  return { sent, uploads, state };
}

const planned = { status: 200, body: { plan_id: 'pl-1', preview: [{ i: 0, op: 'attach' }] } };

test('the phone bar jumps to the sections', async ({ page }) => {
  await open(page, () => planned);
  const bar = page.getByTestId('phone-bar');
  await expect(bar).toBeVisible();
  await bar.getByRole('button', { name: 'Contents' }).click();
  await expect(page.getByTestId('phone-contents')).toContainText('Back');
  await page.getByTestId('phone-contents').getByRole('button', { name: 'Claims (1)' }).click();
  await expect(page.getByTestId('phone-contents')).toHaveCount(0);
});

test('a photo from the camera gets a dated name, its caption, and a figure line at the end of the picked section', async ({ page }) => {
  const { sent, uploads } = await open(page, () => planned);
  await page.getByTestId('phone-camera-input').setInputFiles({ name: 'image.jpg', mimeType: 'image/jpeg', buffer: JPEG });
  const sheet = page.getByTestId('photo-sheet');
  await expect(sheet).toBeVisible();
  await expect(page.getByTestId('photo-name')).toContainText(/^photo-\d{4}-\d{2}-\d{2}-\d{6}\.jpg/);
  await page.getByTestId('photo-caption').fill('Front [panel]\nclose up');
  await page.getByTestId('photo-section').selectOption({ label: 'End of “Front”' });
  await page.getByTestId('photo-save').click();
  await expect(sheet).toBeHidden();
  expect(uploads).toHaveLength(1);
  expect(uploads[0]).toMatch(/^photo-.*\.jpg$/);
  const plan = sent.find((e) => e.mode === 'plan') as { ops: Record<string, unknown>[] };
  expect(plan.ops[0]).toMatchObject({ op: 'attach', id: 'CDX-7', filename: uploads[0], caption: 'Front panel close up' });
  expect(plan.ops[1]).toMatchObject({ op: 'update', id: 'CDX-7', expected_version: 'v:4' });
  const body = (plan.ops[1]?.set as { body: string }).body;
  expect(body).toBe(['## Front', '', 'The front panel.', '', `![Front panel close up](file:${uploads[0]})`, '', '## Back', '', 'The back panel.'].join('\n'));
  expect(sent.filter((e) => e.mode === 'apply')).toHaveLength(1);
});

test('files only attaches without touching the text; a changed page saves nothing and says so', async ({ page }) => {
  let conflict = true;
  const { sent } = await open(page, (ops) => (ops.some((o) => o.op === 'update') && conflict ? { status: 409, body: { error: 'conflict', problems: [] } } : planned));
  await page.getByTestId('phone-camera-input').setInputFiles({ name: 'image.jpg', mimeType: 'image/jpeg', buffer: JPEG });
  await page.getByTestId('photo-section').selectOption({ label: 'End of “Back”' });
  await page.getByTestId('photo-save').click();
  await expect(page.getByTestId('photo-msg')).toContainText('the photo is not on it yet');
  expect(sent.filter((e) => e.mode === 'apply')).toHaveLength(0);
  // files only: one attach, no update; the upload is not sent twice
  conflict = false;
  await page.getByTestId('photo-section').selectOption({ label: 'Files only (not in the text)' });
  await page.getByTestId('photo-save').click();
  await expect(page.getByTestId('photo-sheet')).toBeHidden();
  const last = sent.filter((e) => e.mode === 'plan').pop() as { ops: Record<string, unknown>[] };
  expect(last.ops.map((o) => o.op)).toEqual(['attach']);
});

test('after a lost answer, Save sends the same photo change again, though the page has moved on (FT-1524)', async ({ page }) => {
  const { sent, state } = await open(page, () => planned, { eventsRetryMs: 100 });
  const applies: unknown[] = [];
  await page.route('**/api/v1/command', async (r) => {
    const env = r.request().postDataJSON() as { mode: string };
    if (env.mode !== 'apply') return r.fallback();
    applies.push(env);
    if (applies.length === 1) return r.fulfill({ status: 502, contentType: 'text/html', body: 'bad gateway' });
    return r.fulfill({ status: 200, contentType: 'application/json', body: '{"replayed":true,"receipt":"rc-1"}' });
  });
  await page.getByTestId('phone-camera-input').setInputFiles({ name: 'image.jpg', mimeType: 'image/jpeg', buffer: JPEG });
  await page.getByTestId('photo-section').selectOption({ label: 'End of “Front”' });
  await page.getByTestId('photo-save').click();
  await expect(page.getByTestId('photo-msg')).toContainText('it is not known whether this was saved');
  await expect(page.getByTestId('photo-msg')).not.toContainText('Not added');
  // the write was in: the page reads the newer version and body
  state.detail['CDX-7'] = { ...detail, v: 'v:5', article: { ...detail.article, body: `${detail.article.body}\n\nA newer synthetic line.` } } as unknown as MockState['detail'][string];
  const reread = page.waitForResponse((r) => r.url().endsWith('/api/v1/items/CDX-7'));
  state.events.push('event: changed\ndata: {"kind":"item","id":"CDX-7","seq":990}\n\n');
  await reread;
  await expect(page.getByTestId('article')).toContainText('A newer synthetic line.');
  await page.getByTestId('photo-save').click();
  await expect(page.getByTestId('photo-sheet')).toBeHidden();
  expect(applies).toHaveLength(2);
  expect(applies[1]).toEqual(applies[0]);
  expect(sent.filter((e) => e.mode === 'plan')).toHaveLength(1);
});
