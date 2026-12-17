import { expect, openShell, test } from './fixtures';

// Notes (FT-863, mockups 1 and 3). The API is mocked with synthetic data;
// the real routes, the author and the rule that nobody else edits Flynn's
// words are tested in Rust (crates/flynnos-portal-api, crates/flynnosd,
// crates/flynnos-records). What is checked here: who wrote a note is on
// screen, the Mine / Agents / For me filters ask the server for the right
// list, a note opens beside the list on a computer and alone on a phone, and
// a tick box changes only that box, and a line can become a ticket (FT-866).

const T = Date.UTC(2026, 11, 14, 12, 0, 0);

const row = (over: Record<string, unknown>) => ({
  v: 'v:1',
  title: null,
  first_line: '',
  preview: '',
  tags: [],
  pinned: false,
  archived: false,
  for: null,
  label: null,
  source: null,
  author: 'flynn',
  mine: true,
  ticks: { done: 0, all: 0 },
  photos: 0,
  about: [],
  created_ms: T,
  updated_ms: T,
  body: '',
  attachments: [],
  versions: 1,
  notes_about: [],
  ...over,
});

const NOTES = [
  row({
    id: 'NT-1',
    first_line: 'Synthetic shed list',
    preview: 'Synthetic shed list\n- [ ] measure the wall\n- [x] buy hooks',
    body: 'Synthetic shed list\n- [ ] measure the wall\n- [x] buy hooks',
    pinned: true,
    ticks: { done: 1, all: 2 },
    about: [{ id: 'FT-201', kind: 'task', title: 'Synthetic bench', link: 'LK-1' }],
  }),
  row({
    id: 'NT-2',
    title: 'Synthetic hooks found',
    first_line: 'The hooks are in bin 3.',
    preview: 'The hooks are in bin 3.',
    body: 'The hooks are in bin 3.',
    author: 'helper-a',
    mine: false,
    for: 'flynn',
  }),
];

test('the list says who wrote each note, and the filters ask for the right ones', async ({ page }) => {
  const state = await openShell(page, '/notes', { notes: NOTES });
  const main = page.getByRole('main');
  await expect(main.getByRole('heading', { name: 'Notes', exact: true })).toBeVisible();
  await expect(main.getByRole('link', { name: /Synthetic shed list/ })).toContainText('Flynn');
  await expect(main.getByRole('link', { name: /Synthetic hooks found/ })).toContainText('Agent: helper-a');
  await expect(main.getByRole('link', { name: /Synthetic hooks found/ })).toContainText('for you');
  await main.getByRole('button', { name: 'Mine', exact: true }).click();
  await expect(main.getByRole('link', { name: /Synthetic hooks found/ })).toHaveCount(0);
  await main.getByRole('button', { name: 'For me', exact: true }).click();
  await expect(main.getByRole('link', { name: /Synthetic shed list/ })).toHaveCount(0);
  await expect(main.getByRole('link', { name: /Synthetic hooks found/ })).toBeVisible();
  expect(state.calls).toContain('GET /notes');
  // every chip is a 44 px target
  for (const b of await main.getByRole('group', { name: 'Whose notes' }).getByRole('button').all()) {
    expect((await b.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
});

test('a note opens with its tick boxes; ticking one changes only that box', async ({ page }) => {
  const state = await openShell(page, '/notes', { notes: NOTES });
  const main = page.getByRole('main');
  await main.getByRole('link', { name: /Synthetic shed list/ }).click();
  await expect(page).toHaveURL(/\/notes\?id=NT-1$/);
  const pane = main.getByRole('region', { name: 'The open note' });
  await expect(pane.getByRole('heading', { name: 'Synthetic shed list' })).toBeVisible();
  await expect(pane.getByRole('link', { name: /FT-201/ })).toBeVisible();
  const box = pane.getByRole('checkbox', { name: 'measure the wall' });
  await expect(box).not.toBeChecked();
  await box.click();
  await expect.poll(() => state.commands.length).toBeGreaterThan(0);
  const sent = JSON.stringify(state.commands.at(-1));
  expect(sent).toContain('Synthetic shed list\\n- [x] measure the wall\\n- [x] buy hooks');
  // on a phone the list steps aside for the note; on a computer it stays
  const wide = (page.viewportSize()?.width ?? 0) >= 900;
  await expect(main.getByRole('region', { name: 'Notes' })).toBeVisible({ visible: wide });
});

test("an agent's note is labelled as not Flynn's words", async ({ page }) => {
  await openShell(page, '/notes?id=NT-2', { notes: NOTES });
  const pane = page.getByRole('main').getByRole('region', { name: 'The open note' });
  await expect(pane).toContainText('Written by the agent helper-a for you. These are not your words.');
});

test('a tick line becomes a ticket in one plan, and a line already made shows its ticket', async ({ page }) => {
  // FT-866: NT-3 already sparked FT-310 from "buy hooks"; "measure the wall" has no ticket yet
  const sparkedNote = row({
    id: 'NT-3',
    first_line: 'Synthetic gate list',
    preview: 'Synthetic gate list',
    body: 'Synthetic gate list\n- [ ] fix the gate latch\n- [x] buy hooks',
    sparked: [{ id: 'FT-310', kind: 'task', title: 'buy hooks', status: 'done', quote: '- [ ] buy hooks', link: 'LK-31' }],
  });
  await openShell(page, '/notes?id=NT-3', { notes: [sparkedNote] });
  const sent: Record<string, unknown>[] = [];
  await page.route('**/api/v1/command', async (r) => {
    const env = JSON.parse(r.request().postData() ?? '{}') as Record<string, unknown>;
    sent.push(env);
    const body = env.mode === 'plan' ? { plan_id: 'pl-31', preview: [] } : { ok: true, applied: 2, created: ['FT-311'] };
    await r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(body) });
  });
  const pane = page.getByRole('main').getByRole('region', { name: 'The open note' });
  // the box was ticked after the ticket was made: still the same line
  await expect(pane.getByTestId('made')).toHaveText('→ FT-310');
  await pane.getByRole('button', { name: 'Make a ticket from: fix the gate latch' }).click();
  const subject = pane.getByTestId('maker').getByRole('textbox', { name: 'New ticket from this line' });
  await expect(subject).toHaveValue('fix the gate latch');
  await pane.getByRole('button', { name: 'Create ticket' }).click();
  await expect(pane).toContainText('Made FT-311. Your note is unchanged.');
  const planned = sent.find((e) => e.mode === 'plan')!;
  expect(planned.ops).toEqual([
    { op: 'create', kind: 'task', as: '$t', fields: { subject: 'fix the gate latch', origin_note: 'NT-3' } },
    { op: 'link', from: 'NT-3', type: 'sparked', to: '$t', anchor: { quote: '- [ ] fix the gate latch' } },
  ]);
  // nothing touched the note itself
  expect(JSON.stringify(sent)).not.toContain('"op":"update"');
});
