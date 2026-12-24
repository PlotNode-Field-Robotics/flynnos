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

const EDITED = () => row({ id: 'NT-4', first_line: 'Synthetic fence plan', preview: 'Synthetic fence plan', body: 'Synthetic fence plan' });

test('a save with no answer keeps the editor and the draft, and says it is not known whether it was saved', async ({ page }) => {
  // FT-1631. A dropped request cannot say whether the server got it (FT-1524),
  // so the words do not claim that nothing was saved.
  const state = await openShell(page, '/notes?id=NT-4', { notes: [EDITED()] });
  const pane = page.getByRole('main').getByRole('region', { name: 'The open note' });
  await pane.getByRole('button', { name: 'Edit', exact: true }).click();
  const box = pane.getByRole('textbox', { name: 'Note', exact: true });
  await box.fill('Synthetic fence plan, more posts');
  // the open note was read once, not over and over
  expect(state.calls.filter((c) => c === 'GET /notes/NT-4').length).toBeLessThanOrEqual(1);
  await page.route('**/api/**', (r) => r.abort('failed'));
  const reread: string[] = [];
  page.on('request', (r) => reread.push(`${r.method()} ${new URL(r.url()).pathname}`));
  await pane.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(pane.getByRole('alert')).toContainText('it is not known whether this was saved');
  await expect(pane.getByRole('alert')).not.toContainText('Nothing was saved');
  await expect(box).toHaveValue('Synthetic fence plan, more posts');
  await expect(pane).not.toContainText('could not be loaded');
  expect(reread).not.toContain('GET /api/v1/notes/NT-4');
});

test('after a conflict, Save does not write the old draft over the other change', async ({ page }) => {
  // FT-1632
  const note = EDITED();
  await openShell(page, '/notes?id=NT-4', { notes: [note] });
  const sent: { ops: { expected_version: string; set: { body: string } }[] }[] = [];
  await page.route('**/api/v1/command', async (r) => {
    sent.push(JSON.parse(r.request().postData() ?? '{}'));
    if (sent.length > 1) return r.fulfill({ status: 200, contentType: 'application/json', body: '{"ok":true}' });
    Object.assign(note, { v: 'v:2', body: 'Synthetic fence plan, written elsewhere' });
    await r.fulfill({ status: 409, contentType: 'application/json', body: '{"error":"conflict"}' });
  });
  const pane = page.getByRole('main').getByRole('region', { name: 'The open note' });
  await pane.getByRole('button', { name: 'Edit', exact: true }).click();
  const box = pane.getByRole('textbox', { name: 'Note', exact: true });
  await box.fill('Synthetic fence plan, my words');
  const save = pane.getByRole('button', { name: 'Save', exact: true });
  await save.click();
  await expect(pane).toContainText('Synthetic fence plan, written elsewhere');
  await expect(box).toHaveValue('Synthetic fence plan, my words');
  await expect(save).toBeDisabled();
  expect(sent).toHaveLength(1);
  // only a choice made with both texts on screen writes over the other one
  await pane.getByRole('button', { name: 'Keep mine' }).click();
  await save.click();
  await expect.poll(() => sent.length).toBe(2);
  expect(sent[1]!.ops[0]!.expected_version).toBe('v:2');
  expect(sent[1]!.ops[0]!.set.body).toBe('Synthetic fence plan, my words');
});

test('leaving with something typed asks first', async ({ page }) => {
  // FT-1638
  await openShell(page, '/notes', { notes: [EDITED()] });
  const main = page.getByRole('main');
  await main.getByRole('button', { name: 'New note' }).click();
  const box = main.getByRole('textbox', { name: 'Note', exact: true });
  await box.fill('a synthetic unsaved thought');
  let asked = 0;
  page.on('dialog', (d) => {
    asked += 1;
    void d.dismiss();
  });
  await page.getByTestId('top-help').click();
  await expect.poll(() => asked).toBe(1);
  await expect(box).toHaveValue('a synthetic unsaved thought');
  await expect(page).toHaveURL(/\/notes$/);
  // closing the tab is objected to as well
  expect(await page.evaluate(() => dispatchEvent(new Event('beforeunload', { cancelable: true })))).toBe(false);
});

test('opening another note over a draft asks first', async ({ page }) => {
  // FT-1638: on a phone the list is out of sight here, so the way out is All notes
  await openShell(page, '/notes?id=NT-4', { notes: [EDITED()] });
  const pane = page.getByRole('main').getByRole('region', { name: 'The open note' });
  await pane.getByRole('button', { name: 'Edit', exact: true }).click();
  const box = pane.getByRole('textbox', { name: 'Note', exact: true });
  await box.fill('a synthetic unsaved change');
  const wide = (page.viewportSize()?.width ?? 0) >= 900;
  const away = wide ? page.getByRole('main').getByRole('button', { name: 'New note' }) : pane.getByRole('link', { name: 'All notes' });
  page.once('dialog', (d) => void d.dismiss());
  await away.click();
  await expect(box).toHaveValue('a synthetic unsaved change');
  page.once('dialog', (d) => void d.accept());
  await away.click();
  await expect(page).toHaveURL(/\/notes$/);
});

// FT-1640 (item 6): the list beside the open note is read again too
const ELSEWHERE = () => row({ id: 'NT-5', first_line: 'Synthetic note from elsewhere', preview: 'Synthetic note from elsewhere', body: 'Synthetic note from elsewhere' });
const listReads = (calls: string[]) => calls.filter((c) => c === 'GET /notes').length;

test('a burst of live changes reads the list once; the new note shows and search and draft stay', async ({ page }) => {
  const state = await openShell(page, '/notes', { notes: [EDITED()], eventsRetryMs: 100 });
  const main = page.getByRole('main');
  await expect(main.getByRole('link', { name: /Synthetic fence plan/ })).toBeVisible();
  const search = main.locator('input[type="search"]');
  await search.fill('Synthetic');
  await expect.poll(() => listReads(state.calls)).toBe(2);
  await main.getByRole('button', { name: 'New note' }).click();
  const box = main.getByRole('textbox', { name: 'Note', exact: true });
  await box.fill('a synthetic unsaved thought');
  state.notes.push(ELSEWHERE());
  state.events.push(...[990, 991, 992].map((seq) => `event: changed\ndata: {"kind":"item","id":"NT-5","seq":${seq}}\n\n`));
  // on a phone the list is out of sight behind the draft, so count the row, not its visibility
  await expect(main.locator('a.row', { hasText: 'Synthetic note from elsewhere' })).toHaveCount(1);
  expect(listReads(state.calls)).toBe(3);
  await expect(search).toHaveValue('Synthetic');
  await expect(box).toHaveValue('a synthetic unsaved thought');
});

test('coming back to the tab reads the list again, and a failed read keeps it', async ({ page }) => {
  const state = await openShell(page, '/notes', { notes: [EDITED()] });
  const main = page.getByRole('main');
  await expect(main.getByRole('link', { name: /Synthetic fence plan/ })).toBeVisible();
  const back = () => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  state.notes.push(ELSEWHERE());
  await back();
  await expect(main.getByRole('link', { name: /Synthetic note from elsewhere/ })).toBeVisible();
  let failed = 0;
  await page.route('**/api/v1/notes', (r) => {
    failed += 1;
    return r.abort('failed');
  });
  await back();
  await expect.poll(() => failed).toBe(1);
  // give the page the time to show a failure, were it going to
  await page.waitForTimeout(300);
  await expect(main.getByRole('link', { name: /Synthetic note from elsewhere/ })).toBeVisible();
  await expect(main.getByText('The notes could not be loaded')).toHaveCount(0);
});
