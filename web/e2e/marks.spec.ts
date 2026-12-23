import { expect, openShell, test } from './fixtures';
import { markRow, mockApi, newState, type MockState } from './mockapi';

// Highlights, underline, notes and stars on a GEM page (FT-716), against a
// mocked /api/v1/marks and command route. The page and every mark are synthetic.

type Page = Parameters<typeof openShell>[0];

const TARGET = 'gem:item-kind/demo_marks';
const DEMO = {
  kind: 'item-kind',
  slug: 'demo_marks',
  id: 'demo_marks',
  summary: 'A synthetic page for marks',
  stub: false,
  body: [
    '# demo_marks',
    '',
    'Use a mark when words matter. Keep the `brass` lantern near **the door** and read [the guide](/help?p=item-kind/demo_thing) twice.',
    '',
    '## Fields',
    '',
    '| Field | What goes in it |',
    '|---|---|',
    '| `alpha` | The steps that make it happen |',
    '| `beta` | Another cell with `code` inside |',
    '',
    '## Why',
    '',
    'The same words sit here, after a lamp.',
    '',
    'The same words sit here, after a door.',
    '',
  ].join('\n'),
};

/** The page, with the marks the server already holds. */
async function open(page: Page, seed: (s: MockState) => void = () => undefined, over: Partial<MockState> = {}) {
  const base = newState();
  seed(base);
  const shell = await openShell(page, '/help?p=item-kind/demo_marks', { gem: [...base.gem, DEMO], marks: base.marks, ...over });
  // the marks are read once the page is up: wait for the star that says so
  if (over.marks?.on !== false) await expect(page.getByTestId('mark-star')).toBeVisible();
  return shell;
}

/** Select words of the page text (they may cross code, bold, a link or a cell), as a keyboard or a drag would. */
async function select(page: Page, from: string, to = from, nth = 0) {
  const ok = await page.evaluate(
    ([a, b, n]) => {
      const body = document.querySelector('[data-testid="help-body"]')!;
      const walk = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
      const nodes: { at: number; node: Text }[] = [];
      let all = '';
      for (let t = walk.nextNode() as Text | null; t; t = walk.nextNode() as Text | null) {
        nodes.push({ at: all.length, node: t });
        all += t.data;
      }
      let i = -1;
      for (let k = 0; k <= (n as number); k++) i = all.indexOf(a as string, i + 1);
      if (i < 0) return false;
      const j = all.indexOf(b as string, i) + (b as string).length;
      const at = (o: number, end: boolean) => {
        for (let k = nodes.length - 1; k >= 0; k--) {
          const x = nodes[k]!;
          if (end ? o > x.at : o >= x.at) return [x.node, o - x.at] as const;
        }
        return [nodes[0]!.node, 0] as const;
      };
      const r = document.createRange();
      r.setStart(...at(i, false));
      r.setEnd(...at(j, true));
      getSelection()!.removeAllRanges();
      getSelection()!.addRange(r);
      return true;
    },
    [from, to, nth] as const,
  );
  expect(ok, `words "${from}" are on the page`).toBe(true);
}

const bar = (page: Page) => page.getByRole('toolbar', { name: 'Mark the selected words' });
const body = (page: Page) => page.getByTestId('help-body');

/** Select words and press one button of the bar. */
async function mark(page: Page, words: string, button: string, to = words) {
  await select(page, words, to);
  await expect(bar(page)).toBeVisible();
  await bar(page).getByRole('button', { name: button, exact: true }).click();
  await expect(bar(page)).toHaveCount(0);
}

/** The notes, in the panel beside the page or in the sheet, whichever this window has. */
async function notes(page: Page) {
  const panel = page.getByTestId('mark-notes');
  if (!(await panel.isVisible())) await page.getByRole('button', { name: 'Your notes' }).click();
  await expect(panel).toBeVisible();
  return panel;
}

/** Open the note of the card with these words: in a sheet its buttons are always there, beside the page they come with a press. */
async function editNote(panel: ReturnType<Page['getByTestId']>, words: string) {
  const card = panel.locator('li', { hasText: words });
  const edit = card.getByRole('button', { name: 'Edit note' });
  if (!(await edit.isVisible())) await card.getByRole('button', { name: words }).click();
  await edit.click();
}

const closeSheet = async (page: Page) => {
  const sheet = page.getByRole('dialog', { name: 'Your notes' });
  if (await sheet.isVisible()) await sheet.getByRole('button', { name: 'Close' }).click();
  await expect(sheet).toHaveCount(0);
};

const stored = (s: MockState) => s.marks.list.map((m) => `${m.style}:${m.quote ?? m.note ?? ''}`);
const phone = (page: Page) => (page.viewportSize()?.width ?? 1440) < 700;

test('each style makes a mark that is drawn, kept and drawn again after a reload', async ({ page }) => {
  const s = await open(page);
  await mark(page, 'Use a mark', 'Yellow highlight');
  await mark(page, 'when words matter', 'Green highlight');
  await mark(page, 'brass', 'Blue highlight');
  await mark(page, 'the door', 'Bold');
  await mark(page, 'read', 'Underline');
  await expect.poll(() => s.marks.list.length).toBe(5);
  expect(stored(s)).toEqual(['yellow:Use a mark', 'green:when words matter', 'blue:brass', 'bold:the door', 'underline:read']);
  const b = body(page);
  await expect(b.locator('.mk.y')).toHaveText('Use a mark');
  await expect(b.locator('.mk.g')).toHaveText('when words matter');
  await expect(b.locator('.mk.b')).toHaveText('brass');
  await expect(b.locator('.mk.s')).toHaveText('the door');
  await expect(b.locator('.mk.u')).toHaveText('read');
  // the words around it and its heading are kept with the quote
  expect(s.marks.writes[0]).toMatchObject({ fields: { target: TARGET, style: 'yellow', quote: 'Use a mark', after: expect.stringContaining('when words matter') } });
  await page.reload();
  await expect(b.locator('.mk')).toHaveCount(5);
  await expect(b.locator('.mk.y')).toHaveText('Use a mark');
});

test('a mark may cross code, bold, a link, a cell and several paragraphs, and leaves them whole', async ({ page }) => {
  const s = await open(page);
  await mark(page, 'Keep the ', 'Yellow highlight', 'twice.');
  await mark(page, 'The steps', 'Green highlight', 'Another cell with');
  await mark(page, 'inside', 'Blue highlight', 'after a lamp');
  await expect.poll(() => s.marks.list.length).toBe(3);
  expect(s.marks.list[0]!.quote).toBe('Keep the brass lantern near the door and read the guide twice.');
  expect(s.marks.list[1]!.quote).toBe('The steps that make it happen beta Another cell with');
  const b = body(page);
  // the code, the bold text and the link are the same elements as before, with the mark inside
  await expect(b.locator('code', { hasText: 'brass' })).toHaveCount(1);
  await expect(b.locator('strong')).toHaveText('the door');
  await expect(b.locator('a', { hasText: 'the guide' })).toHaveAttribute('href', '/help?p=item-kind/demo_thing');
  await expect(b.locator('a .mk.y')).toHaveText('the guide');
  await expect(b.locator('td .mk.g').first()).toHaveText('The steps that make it happen');
  // the page text is not changed by the marks
  await expect(b.locator('p').first()).toContainText('Keep the brass lantern near the door and read the guide twice.');
});

test('a note has a number on the page that a copy does not hold, and its words are in the list', async ({ page }) => {
  const s = await open(page);
  await select(page, 'lantern near');
  await bar(page).getByRole('button', { name: 'Add a note' }).click();
  const field = page.getByLabel('Note on these words');
  await expect(field).toBeFocused();
  await field.fill('Ask before moving it.');
  await expect.poll(() => stored(s)).toEqual(['note:lantern near']);
  expect(s.marks.list[0]!.note).toBe('Ask before moving it.');
  const num = body(page).locator('.nn');
  await expect(num).toHaveAttribute('aria-label', 'Note 1');
  // the number is drawn by the style sheet: it has no text to copy, find or print
  await expect(num).toHaveText('');
  await expect(body(page).locator('.mk.n')).toHaveText('lantern near');
  expect(await body(page).evaluate((el) => (el as HTMLElement).innerText.includes('1'))).toBe(false);
});

test('the note on the page is saved when typing stops', async ({ page }) => {
  const s = await open(page);
  const panel = await notes(page);
  await panel.getByLabel('Note on this page').fill('Check this page against the task page.');
  await expect(panel.getByTestId('mark-state')).toHaveText('Saving');
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
  expect(s.marks.list.map((m) => [m.style, m.note])).toEqual([['page_note', 'Check this page against the task page.']]);
  // typing again changes the same mark
  await panel.getByLabel('Note on this page').fill('Check it twice.');
  await panel.getByLabel('Note on this page').blur();
  await expect.poll(() => s.marks.list[0]?.note).toBe('Check it twice.');
  expect(s.marks.list).toHaveLength(1);
});

test('words that moved are found again, words that are gone need a look, and Place again fixes it', async ({ page }) => {
  const s = await open(page, (st) => {
    // the page changed around it: the words are there once, the words around them are not
    markRow(st, { target: TARGET, style: 'yellow', quote: 'brass lantern', before: 'an old line about ', after: ' that was cut', section: 'Gone' });
    markRow(st, { target: TARGET, style: 'green', quote: 'words that were cut', before: 'a line that ', after: ' from the page' });
  });
  await expect.poll(() => body(page).locator('.mk.y').allTextContents().then((t) => t.join(''))).toBe('brass lantern');
  await expect(body(page).locator('.mk.g')).toHaveCount(0);
  const panel = await notes(page);
  const lost = panel.getByTestId('mark-lost');
  await expect(lost).toHaveCount(1);
  await expect(lost).toContainText('Needs a look: these words are gone from the page');
  await expect(lost).toContainText('words that were cut');
  await lost.getByRole('button', { name: 'Place again' }).click();
  await closeSheet(page);
  await select(page, 'The steps that make it happen');
  const place = page.getByRole('toolbar', { name: 'Place the note again' });
  await expect(place.getByText('Place it on these words?')).toBeVisible();
  await place.getByRole('button', { name: 'Place here' }).click();
  await expect(body(page).locator('.mk.g')).toHaveText('The steps that make it happen');
  await expect.poll(() => s.marks.list.find((m) => m.style === 'green')?.quote).toBe('The steps that make it happen');
  await expect(page.getByTestId('mark-lost')).toHaveCount(0);
});

test('Delete takes a mark that needs a look away, and its words are never guessed between equal places', async ({ page }) => {
  const s = await open(page, (st) => {
    // two places read the same, with the same words around: no guess
    markRow(st, { target: TARGET, style: 'yellow', quote: 'The same words sit here', before: 'before', after: 'after', section: 'Why' });
  });
  await expect(body(page).locator('.mk')).toHaveCount(0);
  const panel = await notes(page);
  const lost = panel.getByTestId('mark-lost');
  await expect(lost).toContainText('these words are on the page more than once');
  await lost.getByRole('button', { name: 'Delete' }).click();
  await expect(lost).toHaveCount(0);
  await expect.poll(() => s.marks.list.length, { timeout: 15_000 }).toBe(0);
});

test('where the words around it make one place clearly better, it is placed there', async ({ page }) => {
  await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'blue', quote: 'The same words sit here', before: 'sit here, after a lamp. ', after: ', after a door.', section: 'Why' });
  });
  await expect(body(page).locator('.mk.b')).toHaveCount(1);
  await expect(body(page).locator('p', { hasText: 'after a door' }).locator('.mk.b')).toHaveText('The same words sit here');
});

test('a page that was reached by an old name shows the marks of the page really shown', async ({ page }) => {
  const base = newState();
  markRow(base, { target: TARGET, style: 'yellow', quote: 'Use a mark' });
  const part = { kind: 'status', slug: 'demo_marks.part', id: 'demo_marks.part', summary: 'a part', stub: false, part_of: 'item-kind/demo_marks', body: '### part\n' };
  await openShell(page, '/help?p=status/demo_marks.part', { gem: [...base.gem, DEMO, part], marks: base.marks });
  await expect(body(page).locator('.mk.y')).toHaveText('Use a mark');
});

test('with no connection the change waits on the device and goes once when it is back', async ({ page }) => {
  const s = await open(page);
  s.marks.down = true;
  await mark(page, 'Use a mark', 'Yellow highlight');
  await expect(body(page).locator('.mk.y')).toHaveText('Use a mark');
  const panel = await notes(page);
  await expect(panel.getByTestId('mark-state')).toHaveText('Waiting for the connection');
  // a second change to the same mark that was not sent joins the first
  s.marks.down = false;
  await page.evaluate(() => dispatchEvent(new Event('online')));
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
  expect(s.marks.list).toHaveLength(1);
  expect(s.marks.writes).toHaveLength(1);
});

test('a lost answer never makes a second mark', async ({ page }) => {
  const s = await open(page);
  s.marks.lose = 1;
  await mark(page, 'Use a mark', 'Green highlight');
  // the server wrote it; the answer never came
  await expect.poll(() => s.marks.list.length).toBe(1);
  const panel = await notes(page);
  await expect(panel.getByTestId('mark-state')).toHaveText('Waiting for the connection');
  await page.evaluate(() => dispatchEvent(new Event('online')));
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
  expect(s.marks.list).toHaveLength(1);
  await expect(body(page).locator('.mk.g')).toHaveCount(1);
});

test('a create that may have reached the server is sent unchanged after a reload', async ({ page }) => {
  const s = await open(page);
  s.marks.lose = 1;
  let panel = await notes(page);
  await panel.getByLabel('Note on this page').fill('first words');
  await panel.getByLabel('Note on this page').blur();
  // the server wrote it; the answer never came, and then the connection is gone
  await expect.poll(() => s.marks.list.length).toBe(1);
  await expect(panel.getByTestId('mark-state')).toHaveText('Waiting for the connection');
  s.marks.down = true;
  await page.reload();
  await expect(page.getByTestId('mark-star')).toBeVisible();
  panel = await notes(page);
  await panel.getByLabel('Note on this page').fill('second words');
  await panel.getByLabel('Note on this page').blur();
  // the later words are a change of their own: the create keeps the words its key was sent with
  await expect.poll(() => queued(page).then((q) => q.map((e) => e.op))).toEqual(['create', 'update']);
  expect((await queued(page))[0]).toMatchObject({ tried: true, fields: { note: 'first words' } });
  s.marks.down = false;
  await page.evaluate(() => dispatchEvent(new Event('online')));
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
  expect(s.marks.list).toHaveLength(1);
  expect(s.marks.list[0]!.note).toBe('second words');
});

test('a note changed on two devices keeps what was typed and shows the other', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'note', quote: 'lantern near', note: 'first words' });
  });
  const panel = await notes(page);
  // the other device changes it while this page still has the old version
  s.marks.list[0]!.note = 'words from the other device';
  s.marks.list[0]!.v = 'v:2';
  await editNote(panel, 'lantern near');
  await panel.getByLabel('Note on these words').fill('words typed here');
  await panel.getByLabel('Note on these words').blur();
  const alert = panel.getByRole('group', { name: 'Changed on another device' });
  await expect(alert).toContainText('words typed here');
  await expect(alert).toContainText('words from the other device');
  await expect(panel.getByTestId('mark-state')).toHaveText('Not saved');
  await alert.getByRole('button', { name: 'Keep mine' }).click();
  await expect.poll(() => s.marks.list[0]!.note).toBe('words typed here');
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
});

test('Remove says so, and Undo stops it', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'yellow', quote: 'Use a mark' });
  });
  await select(page, 'Use a mark');
  await expect(bar(page).getByRole('button', { name: 'Yellow highlight' })).toHaveAttribute('aria-pressed', 'true');
  await bar(page).getByRole('button', { name: 'Remove mark' }).click();
  await expect(body(page).locator('.mk')).toHaveCount(0);
  const toast = page.getByTestId('mark-undo');
  await expect(toast).toContainText('Removed.');
  await toast.getByRole('button', { name: 'Undo' }).click();
  await expect(body(page).locator('.mk.y')).toHaveText('Use a mark');
  await expect(toast).toHaveCount(0);
  await page.waitForTimeout(500);
  expect(s.marks.list).toHaveLength(1);
});

test('Remove goes to the server when Undo is not pressed', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'green', quote: 'Use a mark' });
  });
  await select(page, 'Use a mark');
  await bar(page).getByRole('button', { name: 'Remove mark' }).click();
  await expect.poll(() => s.marks.list.length, { timeout: 15_000 }).toBe(0);
  await expect(page.getByTestId('mark-undo')).toHaveCount(0);
});

test('pressing a mark offers to change its colour', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'yellow', quote: 'Use a mark' });
  });
  await body(page).locator('.mk.y').click();
  // the cursor that a press moves (told late by Safari) does not close the bar
  await page.evaluate(() => document.dispatchEvent(new Event('selectionchange')));
  await page.waitForTimeout(400);
  await expect(bar(page)).toBeVisible();
  await bar(page).getByRole('button', { name: 'Blue highlight' }).click();
  await expect(body(page).locator('.mk.b')).toHaveText('Use a mark');
  await expect.poll(() => s.marks.list[0]!.style).toBe('blue');
  // a press anywhere else does
  await body(page).locator('.mk.b').click();
  await expect(bar(page)).toBeVisible();
  await body(page).getByText('after a door').click();
  await expect(bar(page)).toHaveCount(0);
});

test('the star marks a page as a favourite, and the front page lists it', async ({ page }) => {
  const s = await open(page);
  const star = page.getByTestId('mark-star');
  await expect(star).toHaveAttribute('aria-pressed', 'false');
  await star.click();
  await expect(star).toHaveAttribute('aria-pressed', 'true');
  await expect.poll(() => stored(s)).toEqual(['star:']);
  await page.goto('/help');
  const favs = page.getByTestId('gem-favs');
  await expect(favs.getByRole('link', { name: /Demo marks/ })).toBeVisible();
  await favs.getByRole('link', { name: /Demo marks/ }).click();
  await expect(star).toHaveAttribute('aria-pressed', 'true');
});

test('with no favourites the front page has no Favourites; two stars from two devices show one and Un-star takes both', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'star' });
    markRow(st, { target: TARGET, style: 'star' });
  });
  await page.goto('/help');
  await expect(page.getByTestId('gem-favs').getByRole('listitem')).toHaveCount(1);
  await page.getByTestId('gem-favs').getByRole('link').click();
  const star = page.getByTestId('mark-star');
  await expect(star).toHaveAttribute('aria-pressed', 'true');
  await star.click();
  await expect.poll(() => s.marks.list.length).toBe(0);
  await page.goto('/help');
  await expect(page.getByRole('navigation', { name: 'GEM pages' })).toBeVisible();
  await expect(page.getByTestId('gem-favs')).toHaveCount(0);
});

test('a change on another device is read when the change stream says so', async ({ page }) => {
  const s = await open(page, () => undefined, { eventsRetryMs: 100 });
  await expect(body(page).locator('.mk')).toHaveCount(0);
  markRow(s, { target: TARGET, style: 'yellow', quote: 'Use a mark' });
  s.events.push('event: changed\ndata: {"kind":"mark","id":"MK-1","seq":99}\n\n');
  await expect(body(page).locator('.mk.y')).toHaveText('Use a mark');
});

test('with no marks on the server the page is as it always was', async ({ page }) => {
  await open(page, () => undefined, { marks: { ...newState().marks, on: false } });
  await expect(body(page).getByText('Use a mark when words matter.')).toBeVisible();
  await expect(page.getByTestId('mark-star')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Your notes' })).toHaveCount(0);
  await select(page, 'Use a mark');
  await page.waitForTimeout(400);
  await expect(page.getByRole('toolbar')).toHaveCount(0);
  await expect(body(page).locator('[data-o]')).toHaveCount(0);
});

test('the bar is above the words on a computer and docked at the bottom on a phone', async ({ page }) => {
  await open(page);
  await select(page, 'brass lantern');
  await expect(bar(page)).toBeVisible();
  const box = (await bar(page).boundingBox())!;
  const view = page.viewportSize()!;
  if (phone(page)) {
    expect(box.y + box.height).toBeLessThanOrEqual(view.height);
    expect(box.y).toBeGreaterThan(view.height / 2);
    expect(box.x).toBeLessThan(20);
    for (const b of await bar(page).getByRole('button').all()) expect((await b.boundingBox())!.height).toBeGreaterThanOrEqual(44);
  } else {
    const words = (await page.evaluate(() => getSelection()!.getRangeAt(0).getBoundingClientRect().top))!;
    expect(box.y + box.height).toBeLessThanOrEqual(words);
  }
});

test('the bar is reached from the keyboard, moves with the arrows and Escape closes it', async ({ page }) => {
  await open(page);
  await select(page, 'brass lantern');
  await expect(bar(page)).toBeVisible();
  await page.keyboard.press('Alt+KeyM');
  await expect(bar(page).getByRole('button', { name: 'Yellow highlight' })).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(bar(page).getByRole('button', { name: 'Green highlight' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(bar(page)).toHaveCount(0);
});

test('a selection outside the page text does nothing', async ({ page }) => {
  await open(page);
  await page.evaluate(() => {
    const h = document.querySelector('.doc h1')!;
    const r = document.createRange();
    r.selectNodeContents(h);
    getSelection()!.removeAllRanges();
    getSelection()!.addRange(r);
  });
  await page.waitForTimeout(400);
  await expect(bar(page)).toHaveCount(0);
});

// ---- the review of PR 537 (FT-716) ----

/** What the marks database holds on this device: the unsent changes. */
const queued = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<Record<string, unknown>[]>((resolve) => {
        const open = indexedDB.open('flynn-marks');
        open.onupgradeneeded = () => open.transaction?.abort();
        open.onerror = () => resolve([]);
        open.onsuccess = () => {
          const g = open.result.transaction('queue').objectStore('queue').getAll();
          g.onsuccess = () => resolve(g.result as Record<string, unknown>[]);
          g.onerror = () => resolve([]);
        };
      }),
  );

const DRAFT = 'flynnos-mark-draft';

test('signing out says how many marks and notes were never sent, and takes them with it', async ({ page }) => {
  const s = await open(page);
  s.marks.down = true;
  await mark(page, 'Use a mark', 'Yellow highlight');
  const panel = await notes(page);
  await panel.getByLabel('Note on this page').fill('A thought that never got to the server');
  await panel.getByLabel('Note on this page').blur();
  await expect(panel.getByTestId('mark-state')).toHaveText('Waiting for the connection');
  await expect.poll(() => queued(page).then((q) => q.length)).toBe(2);

  await page.goto('/security');
  await expect(page.getByText('Synthetic phone').first()).toBeVisible();
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page.getByRole('alert').filter({ hasText: '1 unsent mark change and 1 unsent note will be lost' })).toBeVisible();
  // Cancel keeps them
  await page.getByRole('button', { name: 'Cancel' }).click();
  expect(await queued(page)).toHaveLength(2);
  // signing out everywhere says it too
  await page.getByRole('button', { name: 'Sign out everywhere' }).click();
  await expect(page.getByRole('alert').filter({ hasText: '1 unsent mark change and 1 unsent note on this device will be lost' })).toBeVisible();
  await page.getByRole('button', { name: 'Cancel' }).click();

  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await page.getByRole('button', { name: 'Sign out and lose them' }).click();
  await expect(page.getByRole('button', { name: 'Sign in with a passkey' })).toBeVisible();
  await expect.poll(() => queued(page)).toEqual([]);
});

test('an entry the server keeps failing on is set aside after three tries, and the rest goes on', async ({ page }) => {
  const s = await open(page);
  s.marks.fail = ['Use a mark'];
  await mark(page, 'Use a mark', 'Yellow highlight');
  await expect.poll(() => s.marks.failed).toBe(1);
  await mark(page, 'The steps that make it happen', 'Green highlight');
  const panel = await notes(page);
  await expect(panel.getByTestId('mark-state')).toHaveText('Waiting for the connection');
  // each time the connection comes back the same entry fails again, until it is set aside at the third
  await expect
    .poll(async () => {
      await page.evaluate(() => dispatchEvent(new Event('online')));
      return s.marks.failed;
    })
    .toBeGreaterThanOrEqual(3);
  // the other mark was not held up for ever
  await expect.poll(() => stored(s)).toEqual(['green:The steps that make it happen']);
  await expect(panel.getByTestId('mark-state')).toHaveText('Not saved');
  const card = panel.locator('li', { hasText: 'Use a mark' });
  await expect(card).toContainText('The server could not take this change');
  await expect(card.getByRole('button', { name: 'Try again' })).toBeVisible();
  await card.getByRole('button', { name: 'Discard' }).click();
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
  // (the send of the other mark gave it one more try, which failed too)
  expect(s.marks.failed).toBeGreaterThanOrEqual(3);
});

test('words typed when the page is hidden go into the queue at once', async ({ page }) => {
  const s = await open(page);
  s.marks.down = true;
  const panel = await notes(page);
  await panel.getByLabel('Note on this page').fill('The last words typed');
  // typed a moment ago, not sent yet: the draft is already kept, in a place that needs no waiting
  expect(await page.evaluate((k) => localStorage.getItem(k), DRAFT)).toContain('The last words typed');
  await page.evaluate(() => dispatchEvent(new Event('pagehide')));
  await expect.poll(() => queued(page).then((q) => JSON.stringify(q))).toContain('The last words typed');
  // the queue holds them, so the draft has done its work
  await expect.poll(() => page.evaluate((k) => localStorage.getItem(k), DRAFT)).toBeNull();
  expect(s.marks.list).toHaveLength(0);
});

test('words left only as a draft are put back on the next start', async ({ page }) => {
  const s = await open(page);
  await page.evaluate(
    ([k, t]) => localStorage.setItem(k as string, JSON.stringify([{ k: `page:${t}`, target: t, mark: null, text: 'Typed just before closing' }])),
    [DRAFT, TARGET],
  );
  await page.reload();
  await expect(page.getByTestId('mark-star')).toBeVisible();
  await expect.poll(() => stored(s)).toEqual(['page_note:Typed just before closing']);
  await expect.poll(() => page.evaluate((k) => localStorage.getItem(k), DRAFT)).toBeNull();
  const panel = await notes(page);
  await expect(panel.getByLabel('Note on this page')).toHaveValue('Typed just before closing');
});

test('a change to a mark that was never saved can be seen and discarded', async ({ page }) => {
  await open(page);
  // what a crash between the create and its follow-up could have left: a change with a local id and no create
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const open = indexedDB.open('flynn-marks');
        open.onsuccess = () => {
          const tx = open.result.transaction('queue', 'readwrite');
          tx.objectStore('queue').put({ n: 1_800_000_000_000.5, key: 'portal-mark-ghost', op: 'update', id: 'local-ghost', set: { style: 'green' }, state: 'waiting', why: null });
          tx.oncomplete = () => resolve();
        };
      }),
  );
  await page.reload();
  const panel = await notes(page);
  await expect(panel.getByTestId('mark-state')).toHaveText('Not saved');
  const apart = panel.getByTestId('mark-apart');
  await expect(apart).toContainText('never saved');
  await apart.getByRole('button', { name: 'Discard' }).click();
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
  await expect.poll(() => queued(page)).toEqual([]);
});

test('two tabs send a waiting change once', async ({ page }) => {
  const s = await open(page);
  s.marks.down = true;
  await mark(page, 'Use a mark', 'Yellow highlight');
  await expect.poll(() => queued(page).then((q) => q.length)).toBe(1);
  const other = await page.context().newPage();
  await mockApi(other, s);
  await other.goto('/help?p=item-kind/demo_marks');
  await expect(other.getByTestId('help-body').locator('.mk.y')).toHaveText('Use a mark');
  s.marks.down = false;
  await Promise.all([page, other].map((p) => p.evaluate(() => dispatchEvent(new Event('online')))));
  await expect.poll(() => s.marks.list.length).toBe(1);
  await page.waitForTimeout(800);
  // one request, not one from each tab
  expect(s.marks.sent).toBe(1);
  await other.close();
});

test('a tab with a pre-send copy does not change a create another tab has sent', async ({ page }) => {
  const s = await open(page);
  // the first tab's send waits for the queue lock, so the second tab loads the create unsent
  await page.evaluate(
    () =>
      new Promise<void>((granted) => {
        void navigator.locks.request('flynnos-marks-queue', () => new Promise<void>((release) => {
          (window as unknown as { release: () => void }).release = release;
          granted();
        }));
      }),
  );
  let answer = () => {};
  const held = new Promise<void>((r) => (answer = r));
  let asked = 0;
  await page.route('**/api/v1/command', async (route) => {
    asked += 1;
    await held;
    await route.fallback();
  });
  const first = await notes(page);
  await first.getByLabel('Note on this page').fill('first words');
  await first.getByLabel('Note on this page').blur();
  await expect.poll(() => queued(page).then((q) => q.length)).toBe(1);
  const other = await page.context().newPage();
  await mockApi(other, s);
  await other.goto('/help?p=item-kind/demo_marks');
  const second = await notes(other);
  await expect(second.getByLabel('Note on this page')).toHaveValue('first words');
  await page.evaluate(() => (window as unknown as { release: () => void }).release());
  await expect.poll(() => asked).toBe(1);
  await second.getByLabel('Note on this page').fill('second words');
  await second.getByLabel('Note on this page').blur();
  await expect.poll(() => queued(other).then((q) => q.map((e) => e.op))).toEqual(['create', 'update']);
  answer();
  // the create went out with its own words; the later words followed as a change
  await expect.poll(() => stored(s)).toEqual(['page_note:second words']);
  expect(s.marks.writes.map((w) => w.op)).toEqual(['create', 'update']);
  await other.close();
});

test('a mark the device could not store is still sent', async ({ page }) => {
  const s = await open(page);
  const other = await page.context().newPage();
  await mockApi(other, s);
  await other.goto('/help?p=item-kind/demo_marks');
  await expect(other.getByTestId('mark-star')).toBeVisible();
  // from here every write to the queue fails, as with no room left
  await other.evaluate(() => {
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (this: IDBObjectStore, value: unknown, key?: IDBValidKey) {
      const r = put.call(this, value, key);
      if (this.name === 'queue') this.transaction.abort();
      return r;
    };
  });
  await mark(other, 'Use a mark', 'Yellow highlight');
  await expect.poll(() => stored(s)).toEqual(['yellow:Use a mark']);
  await expect(other.getByTestId('help-body').locator('.mk.y')).toHaveText('Use a mark');
  await other.close();
});

test('a session that ended while the list is read drops no change', async ({ page }) => {
  await open(page);
  let reads = 0;
  await page.route('**/api/v1/marks**', (route) => {
    reads += 1;
    return route.fulfill({ status: 401, json: { error: 'sign_in_required' } });
  });
  // a change to a mark this tab's list does not have yet, as another tab leaves it
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const open = indexedDB.open('flynn-marks');
        open.onsuccess = () => {
          const tx = open.result.transaction('queue', 'readwrite');
          tx.objectStore('queue').put({ n: 1_800_000_000_000.5, key: 'portal-mark-late', op: 'update', id: 'MK-9', set: { style: 'green' }, state: 'waiting', why: null });
          tx.oncomplete = () => resolve();
        };
      }),
  );
  await page.evaluate(() => dispatchEvent(new Event('online')));
  await expect.poll(() => reads).toBeGreaterThan(0);
  await page.waitForTimeout(800);
  expect((await queued(page)).map((e) => e.id)).toEqual(['MK-9']);
});

test('Undo in one tab wins over a delete another tab loaded', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'yellow', quote: 'Use a mark' });
  });
  await select(page, 'Use a mark');
  await bar(page).getByRole('button', { name: 'Remove mark' }).click();
  await expect.poll(() => queued(page).then((q) => q.length)).toBe(1);
  const other = await page.context().newPage();
  await mockApi(other, s);
  await other.goto('/help?p=item-kind/demo_marks');
  await expect(other.getByTestId('mark-star')).toBeVisible();
  await expect(other.getByTestId('help-body').locator('.mk')).toHaveCount(0);
  await page.getByTestId('mark-undo').getByRole('button', { name: 'Undo' }).click();
  // the other tab's turn comes (6 s), reads the disk, and finds nothing to delete
  await expect.poll(() => other.getByTestId('help-body').locator('.mk.y').count(), { timeout: 15_000 }).toBe(1);
  expect(s.marks.list).toHaveLength(1);
  expect(s.marks.sent).toBe(0);
  await other.close();
});

test('a delete whose plan the server lost is planned again', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'green', quote: 'Use a mark' });
  });
  s.marks.expire = 1;
  await select(page, 'Use a mark');
  await bar(page).getByRole('button', { name: 'Remove mark' }).click();
  await expect.poll(() => s.marks.list.length, { timeout: 15_000 }).toBe(0);
  expect(s.marks.expire).toBe(0);
  const panel = await notes(page);
  await expect(panel.getByTestId('mark-state')).toHaveText('Saved');
});

test('with several places, words around it must clearly favour one, or it needs a look', async ({ page }) => {
  await open(page, (st) => {
    // five letters of lead only: the second place is nearly as good
    markRow(st, { target: TARGET, style: 'blue', quote: 'The same words sit here', before: '', after: ', after a door.', section: 'Why' });
  });
  await expect(body(page).locator('.mk')).toHaveCount(0);
  const panel = await notes(page);
  await expect(panel.getByTestId('mark-lost')).toContainText('more than once');
});

test('two marks on the same words: Change and Remove act on the newest', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'yellow', quote: 'Use a mark' });
    markRow(st, { target: TARGET, style: 'green', quote: 'Use a mark' });
  });
  await select(page, 'Use a mark');
  await expect(bar(page).getByRole('button', { name: 'Green highlight' })).toHaveAttribute('aria-pressed', 'true');
  await bar(page).getByRole('button', { name: 'Blue highlight' }).click();
  await expect.poll(() => s.marks.list.map((m) => m.style)).toEqual(['yellow', 'blue']);
});

test('before and after are never cut through a surrogate pair', async ({ page }) => {
  const base = newState();
  const wide = {
    kind: 'item-kind',
    slug: 'demo_wide',
    id: 'demo_wide',
    summary: 'A synthetic page with emoji',
    stub: false,
    body: `# demo_wide\n\nx${'\u{1F600}'.repeat(70)} target words here ${'\u{1F600}'.repeat(70)}y\n`,
  };
  const s = await openShell(page, '/help?p=item-kind/demo_wide', { gem: [...base.gem, wide], marks: base.marks });
  await expect(page.getByTestId('mark-star')).toBeVisible();
  await mark(page, 'target words', 'Yellow highlight');
  await expect.poll(() => s.marks.list.length).toBe(1);
  const row = s.marks.list[0]!;
  for (const text of [row.before ?? '', row.after ?? '']) expect(/\p{Surrogate}/u.test(text)).toBe(false);
  expect(row.before!.length).toBeGreaterThan(100);
});

test('after the bar is used by keyboard the cursor goes back to the page, and Undo can be reached', async ({ page }) => {
  await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'yellow', quote: 'Use a mark' });
  });
  await select(page, 'Use a mark');
  await expect(bar(page)).toBeVisible();
  await page.keyboard.press('Alt+KeyM');
  await page.keyboard.press('Escape');
  await expect(bar(page)).toHaveCount(0);
  await expect(body(page)).toBeFocused();
  // a Remove made with the keyboard hands the cursor to Undo, which stays while it has it
  await select(page, 'Use a mark');
  await expect(bar(page)).toBeVisible();
  await page.keyboard.press('Alt+KeyM');
  await bar(page).getByRole('button', { name: 'Remove mark' }).focus();
  await page.keyboard.press('Enter');
  const undo = page.getByTestId('mark-undo').getByRole('button', { name: 'Undo' });
  await expect(undo).toBeFocused();
  await page.waitForTimeout(7000);
  await expect(undo).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(body(page).locator('.mk.y')).toHaveText('Use a mark');
});

// ---- the second review of PR 537 (FT-716) ----

test('a server that is restarting (503) sets nothing aside, and the waiting notes go out by themselves', async ({ page }) => {
  const s = await open(page);
  s.marks.status = 503;
  await mark(page, 'Use a mark', 'Yellow highlight');
  const panel = await notes(page);
  await panel.getByLabel('Note on this page').fill('A page note while the server restarts');
  await panel.getByLabel('Note on this page').blur();
  await closeSheet(page);
  await mark(page, 'The steps that make it happen', 'Green highlight');
  // many tries in a minute of outage: never the entries' fault, so nothing is set aside
  for (let i = 0; i < 5; i++) {
    await page.evaluate(() => dispatchEvent(new Event('online')));
    await page.waitForTimeout(150);
  }
  const waiting = await notes(page);
  await expect(waiting.getByTestId('mark-state')).toHaveText('Waiting for the connection');
  expect(s.marks.list).toHaveLength(0);
  // the server is back: no click, only the connection coming back
  s.marks.status = 0;
  await page.evaluate(() => dispatchEvent(new Event('online')));
  await expect.poll(() => stored(s).sort()).toEqual(['green:The steps that make it happen', 'page_note:A page note while the server restarts', 'yellow:Use a mark']);
  await expect(waiting.getByTestId('mark-state')).toHaveText('Saved');
});

test('words typed before the page closed, over a note the other device changed meanwhile, give the choice', async ({ page }) => {
  const s = await open(page, (st) => {
    markRow(st, { target: TARGET, style: 'note', quote: 'lantern near', note: 'what the other device wrote' });
  });
  await page.evaluate(
    ([k, t]) =>
      localStorage.setItem(
        k as string,
        JSON.stringify([{ k: 'mark:MK-1', target: t, mark: 'MK-1', text: 'my typed words', was: 'the note as I saw it', key: 'portal-mark-draft-a' }]),
      ),
    [DRAFT, TARGET],
  );
  await page.reload();
  const panel = await notes(page);
  const alert = panel.getByRole('group', { name: 'Changed on another device' });
  await expect(alert).toContainText('my typed words');
  await expect(alert).toContainText('what the other device wrote');
  // nothing was overwritten
  expect(s.marks.list[0]!.note).toBe('what the other device wrote');
  await alert.getByRole('button', { name: 'Keep mine' }).click();
  await expect.poll(() => s.marks.list[0]!.note).toBe('my typed words');
});

test('a draft a note field is still typing is not put back by another tab', async ({ page }) => {
  const s = await open(page);
  // a note field in the middle of a sentence has its draft and holds a lock on it (here: set by hand, so nothing sends it)
  await page.evaluate(
    ([k, t]) => {
      localStorage.setItem(k as string, JSON.stringify([{ k: `page:${t}`, target: t, mark: null, text: 'Words in the middle of typing', was: null, key: 'portal-mark-live' }]));
      void navigator.locks.request(`flynnos-mark-draft-page:${t}`, () => new Promise<void>(() => undefined));
    },
    [DRAFT, TARGET],
  );
  const other = await page.context().newPage();
  await mockApi(other, s);
  await other.goto('/help?p=item-kind/demo_marks');
  await expect(other.getByTestId('mark-star')).toBeVisible();
  await other.waitForTimeout(1500);
  // the other tab made nothing from it: the field that owns it is the one to send it
  expect(stored(s)).toEqual([]);
  expect(await other.evaluate((k) => localStorage.getItem(k), DRAFT)).toContain('portal-mark-live');
  await other.close();
});

test('the same draft restored by two tabs at once ends in one mark', async ({ page }) => {
  const s = await open(page);
  await page.evaluate(
    ([k, t]) => localStorage.setItem(k as string, JSON.stringify([{ k: `page:${t}`, target: t, mark: null, text: 'Left from before', was: null, key: 'portal-mark-fixed-key' }])),
    [DRAFT, TARGET],
  );
  const other = await page.context().newPage();
  await mockApi(other, s);
  await Promise.all([page.reload(), other.goto('/help?p=item-kind/demo_marks')]);
  await expect(page.getByTestId('mark-star')).toBeVisible();
  await expect.poll(() => stored(s)).toEqual(['page_note:Left from before']);
  await page.waitForTimeout(1200);
  expect(stored(s)).toEqual(['page_note:Left from before']);
  expect(s.marks.keys.has('portal-mark-fixed-key')).toBe(true);
  await other.close();
});
