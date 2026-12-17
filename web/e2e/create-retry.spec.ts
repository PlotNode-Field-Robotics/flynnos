import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';
import type { MockItem, MockState } from './mockapi';

// FT-694: Create on the New ticket form when the answer is lost. The same try
// is sent again under the same key and gives the one ticket back. The mock
// keeps keys and plans as the server does; the real rules are tested in Rust
// (crates/flynnos-tron/tests/undo_seen.rs, crates/flynnosd/src/portal.rs).

const SUBJECT = 'Synthetic roof panels';
const row = (n: number, kind: string, title: string): MockItem => ({ id: `FT-${n}`, kind, title, status: 'todo', tags: [], updated: 1_760_000_000_000 + n, v: 'v:1', seq: n });
const page_ = (i: MockItem) => ({ id: i.id, kind: i.kind, v: i.v, title: i.title, created: i.updated, updated: i.updated, closed: null, provenance: { by: 'flynn', prov: 'flynn' }, fields: [], parent: null, children: [], links: [], attachments: [], history: [], comments: [] });

const form = (page: Page) => page.locator('[data-new-ticket]');
const create = (page: Page) => form(page).getByRole('button', { name: 'Create', exact: true });
const unknown = (page: Page) => form(page).locator('[data-new-ticket-unknown]');
const subject = (page: Page) => form(page).getByRole('textbox', { name: /^Subject/ });
const made = (s: MockState) => s.items.filter((i) => i.title.startsWith('Synthetic roof'));
const sent = (s: MockState, mode: string) => s.commands.filter((c) => c.mode === mode);

/** The form with a subject and one blocker. */
async function filled(page: Page, over: Partial<MockState> = {}) {
  const items = [row(31, 'task', 'Synthetic slab'), row(60, 'epic', 'Synthetic greenhouse')];
  const state = await openShell(page, '/views?kind=task&new=1', { items, detail: Object.fromEntries(items.map((i) => [i.id, page_(i)])), head: 100, ...over });
  await subject(page).fill(SUBJECT);
  const by = form(page).getByRole('group', { name: 'Blocked by' });
  await by.getByRole('searchbox').fill('ft-31');
  await page.keyboard.press('Enter');
  await expect(by.locator('[data-blocker="FT-31"]')).toBeVisible();
  return state;
}

for (const [what, as] of [
  ['a dropped connection', null],
  ['a 502 from a gateway', 502],
] as const) {
  test(`${what} after the ticket was made: Create again opens that ticket, with its link and its file, and makes no other`, async ({ page }) => {
    const state = await filled(page, { loseAnswerAs: as });
    state.loseAnswer.add('create');
    await form(page).locator('input[type="file"]').setInputFiles({ name: 'plan.md', mimeType: 'text/plain', buffer: Buffer.from('synthetic') });
    await create(page).click();
    await expect(unknown(page)).toHaveText(
      'No clear answer came back, so it is not known whether the ticket was made. Press Create again: it asks for the same ticket and never makes a second one.',
    );
    await expect(form(page)).not.toContainText('Nothing was written');
    expect(made(state)).toHaveLength(1);
    await create(page).click();
    await expect(page).toHaveURL(/\/i\/FT-61$/);
    expect(made(state)).toHaveLength(1);
    // one plan for the ticket; the same apply twice
    const creates = sent(state, 'plan').filter((c) => (c.ops as { op: string }[]).some((o) => o.op === 'create'));
    expect(creates).toHaveLength(1);
    const [a, b] = sent(state, 'apply');
    expect(b).toEqual(a);
    const d = state.detail['FT-61'] as { links: { id: string }[]; attachments: { filename: string }[] };
    expect(d.links.map((l) => l.id)).toEqual(['FT-31']);
    await expect.poll(() => d.attachments.map((f) => f.filename)).toEqual(['plan.md']);
  });
}

test('a request that never arrived: Create again makes the ticket, once', async ({ page }) => {
  const state = await filled(page);
  let drop = true;
  await page.route('**/api/v1/command', async (r) => {
    if (!drop || (r.request().postDataJSON() as { mode: string }).mode !== 'apply') return r.fallback();
    drop = false;
    return r.abort();
  });
  await create(page).click();
  await expect(unknown(page)).toBeVisible();
  expect(made(state)).toHaveLength(0);
  await create(page).click();
  await expect(page).toHaveURL(/\/i\/FT-61$/);
  expect(made(state)).toHaveLength(1);
});

test('a failed plan and a real refusal keep their own words, and the next Create is a new try', async ({ page }) => {
  const state = await filled(page);
  const error = form(page).locator('[data-new-ticket-error]');
  let fail = 'plan';
  await page.route('**/api/v1/command', async (r) => {
    const mode = (r.request().postDataJSON() as { mode: string }).mode;
    if (mode !== fail) return r.fallback();
    if (mode === 'plan') return r.abort();
    return r.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ error: 'refused', message: 'no', problems: [{ message: 'a synthetic rule' }] }) });
  });
  await create(page).click();
  await expect(error).toHaveText('Could not reach the server. Nothing was written.');
  await expect(unknown(page)).toHaveCount(0);
  // the rows cannot be read either: the reason still shows
  await page.route('**/api/v1/index**', (r) => r.abort());
  fail = 'apply';
  await create(page).click();
  await expect(error).toHaveText('The server refused this: a synthetic rule. Nothing was written.');
  await expect(unknown(page)).toHaveCount(0);
  await page.unroute('**/api/v1/index**');
  fail = '';
  await create(page).click();
  await expect(page).toHaveURL(/\/i\/FT-61$/);
  expect(made(state)).toHaveLength(1);
});

test('signed-out or busy answers to the second try do not say the first wrote nothing', async ({ page }) => {
  const state = await filled(page);
  state.loseAnswer.add('create');
  await create(page).click();
  await expect(unknown(page)).toBeVisible();
  let busy = true;
  await page.route('**/api/v1/command', (r) => (busy ? r.fulfill({ status: 429, contentType: 'application/json', body: '{"error":"too_many"}' }) : r.fallback()));
  await create(page).click();
  await expect(create(page)).toBeEnabled();
  await expect(unknown(page)).toContainText('it is not known whether the ticket was made');
  await expect(form(page)).not.toContainText('Nothing was written');
  busy = false;
  await create(page).click();
  await expect(page).toHaveURL(/\/i\/FT-61$/);
  expect(made(state)).toHaveLength(1);
});

test('the plan is gone: it says it is not known, makes nothing by itself, and offers the ticket the list has', async ({ page }) => {
  const state = await filled(page);
  let drop = true;
  await page.route('**/api/v1/command', async (r) => {
    if (!drop || (r.request().postDataJSON() as { mode: string }).mode !== 'apply') return r.fallback();
    drop = false;
    return r.abort();
  });
  await create(page).click();
  await expect(unknown(page)).toBeVisible();
  // the server restarted: its plans are gone
  state.plans.clear();
  await create(page).click();
  await expect(unknown(page)).toContainText(`It is not known whether “${SUBJECT}” was made, and the server cannot tell any more. Look for it in the list`);
  await expect(create(page)).toBeDisabled();
  expect(sent(state, 'plan')).toHaveLength(1);
  expect(made(state)).toHaveLength(0);
  expect((await new AxeBuilder({ page }).include('[data-new-ticket-unknown]').analyze()).violations).toEqual([]);
  if ((page.viewportSize()?.width ?? 0) < 1100) {
    for (const b of await unknown(page).getByRole('button').all()) expect(Math.round((await b.boundingBox())!.height)).toBeGreaterThanOrEqual(44);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(1);
  }
  // the person decides to make it
  await unknown(page).getByRole('button', { name: 'Make a new ticket' }).click();
  await expect(page).toHaveURL(/\/i\/FT-61$/);
  expect(made(state)).toHaveLength(1);
});

test('the plan is gone but a ticket with that subject is there: it can be opened', async ({ page }) => {
  const state = await filled(page);
  state.loseAnswer.add('create');
  await create(page).click();
  await expect(unknown(page)).toBeVisible();
  await page.route('**/api/v1/command', (r) => r.fulfill({ status: 404, contentType: 'application/json', body: '{"error":"plan_not_found"}' }));
  await create(page).click();
  await expect(unknown(page)).toContainText('A ticket with that subject is in the list now:');
  page.once('dialog', (d) => void d.accept());
  await unknown(page).getByRole('button', { name: 'Open FT-61' }).click();
  await expect(page).toHaveURL(/\/i\/FT-61$/);
  expect(made(state)).toHaveLength(1);
});

test('the form changed after a lost answer: nothing is sent until the person chooses', async ({ page }) => {
  const state = await filled(page);
  state.loseAnswer.add('create');
  await create(page).click();
  await expect(unknown(page)).toBeVisible();
  await subject(page).fill(`${SUBJECT}, longer`);
  await expect(unknown(page)).toContainText(`“${SUBJECT}” may have been made already`);
  await expect(create(page)).toBeDisabled();
  await page.keyboard.press('Enter');
  expect(state.commands).toHaveLength(2);
  // typed back, it is the same ticket again
  await subject(page).fill(SUBJECT);
  await expect(create(page)).toBeEnabled();
  await subject(page).fill(`${SUBJECT}, longer`);
  await unknown(page).getByRole('button', { name: 'Find out about the first one' }).click();
  const first = form(page).locator('[data-new-ticket-first]');
  await expect(first).toContainText('The first ticket was made: FT-61.');
  await expect(subject(page)).toHaveValue(`${SUBJECT}, longer`);
  expect(made(state)).toHaveLength(1);
  page.once('dialog', (d) => void d.accept());
  await first.getByRole('button', { name: 'Open FT-61' }).click();
  await expect(page).toHaveURL(/\/i\/FT-61$/);
  expect(made(state)).toHaveLength(1);
});

test('a changed form can be made as a ticket of its own, under a new key', async ({ page }) => {
  const state = await filled(page);
  state.loseAnswer.add('create');
  await create(page).click();
  await expect(unknown(page)).toBeVisible();
  await subject(page).fill(`${SUBJECT}, second lot`);
  await unknown(page).getByRole('button', { name: 'Make a new ticket' }).click();
  await expect(page).toHaveURL(/\/i\/FT-62$/);
  expect(made(state).map((i) => i.title)).toEqual([SUBJECT, `${SUBJECT}, second lot`]);
  const keys = sent(state, 'apply').map((c) => c.idempotency_key);
  expect(new Set(keys).size).toBe(2);
});

// ---- leaving the form while nobody knows (FT-693) ----

const MAYBE = `“${SUBJECT}” may already have been made. Check the list of tickets before you make it again. Leave this form? What you typed is lost.`;
const wide = (page: Page) => (page.viewportSize()?.width ?? 0) >= 1100;

/** Answer the next question, and say what it asked. */
function answer(page: Page, yes: boolean): Promise<string> {
  return new Promise((done) => page.once('dialog', (d) => void (yes ? d.accept() : d.dismiss()).then(() => done(d.message()))));
}

test('leaving the form after a lost answer says the ticket may have been made; No keeps it', async ({ page }) => {
  const state = await filled(page);
  // before any try: the plain question (a phone's sheet just closes, as before)
  if (wide(page)) {
    const plain = answer(page, false);
    await form(page).locator('[data-new-ticket-cancel]').click();
    expect(await plain).toBe('Discard this new ticket? What you typed is lost.');
  }
  state.loseAnswer.add('create');
  await create(page).click();
  await expect(unknown(page)).toBeVisible();
  const ways = wide(page)
    ? [() => form(page).locator('[data-new-ticket-cancel]').click(), () => page.keyboard.press('Escape'), () => page.locator('[data-ticket="FT-31"]').click()]
    : [() => page.getByRole('dialog', { name: 'New ticket' }).getByRole('button', { name: 'Close' }).click(), () => page.keyboard.press('Escape')];
  for (const leave of ways) {
    const asked = answer(page, false);
    await leave();
    expect(await asked).toBe(MAYBE);
    await expect(unknown(page)).toBeVisible();
    await expect(subject(page)).toHaveValue(SUBJECT);
  }
  const asked = answer(page, true);
  await ways[0]!();
  expect(await asked).toBe(MAYBE);
  await expect(form(page)).toHaveCount(0);
  // and the list has it
  await expect(page.locator('[data-ticket="FT-61"]')).toBeVisible();
});

test('a form left while Create is still running gets the new ticket into the list when the answer is lost', async ({ page }) => {
  const state = await filled(page);
  state.loseAnswer.add('create');
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  await page.route('**/api/v1/command', async (r) => {
    if ((r.request().postDataJSON() as { mode: string }).mode === 'apply') await held;
    await r.fallback();
  });
  const sending = page.waitForRequest((r) => r.url().endsWith('/api/v1/command') && (r.postDataJSON() as { mode: string }).mode === 'apply');
  await create(page).click();
  await sending;
  const asked = answer(page, true);
  if (wide(page)) await page.locator('[data-ticket="FT-31"]').click();
  else await page.getByRole('dialog', { name: 'New ticket' }).getByRole('button', { name: 'Close' }).click();
  expect(await asked).toBe(MAYBE);
  await expect(form(page)).toHaveCount(0);
  await expect(page.locator('[data-ticket="FT-61"]')).toHaveCount(0);
  release();
  await expect(page.locator('[data-ticket="FT-61"]')).toBeVisible();
  expect(made(state)).toHaveLength(1);
});
