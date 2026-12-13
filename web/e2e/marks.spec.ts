import { expect, openShell, test } from './fixtures';
import { markRow, newState, type MockState } from './mockapi';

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
    markRow(st, { target: TARGET, style: 'blue', quote: 'The same words sit here', before: 'Keep the lantern. ', after: ', after a door.', section: 'Why' });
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
  await bar(page).getByRole('button', { name: 'Blue highlight' }).click();
  await expect(body(page).locator('.mk.b')).toHaveText('Use a mark');
  await expect.poll(() => s.marks.list[0]!.style).toBe('blue');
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
