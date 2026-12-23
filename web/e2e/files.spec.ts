import type { Locator, Page } from '@playwright/test';
import { expect, openShell, test } from './fixtures';

// Files on a ticket (FT-676): added, read and removed on the ticket page's
// Files tab, and picked in the New ticket form. Runs at 1440 px and 390 px.
// The API is the mock in mockapi.ts; the real upload route is tested in Rust.
// Every file is synthetic.

const CHAT = '# Synthetic chat\n\n- **One:** hello\n- Two: <img src=x onerror="window.__pwned=1">\n';

const textFile = (name: string, text: string) => ({ name, mimeType: 'text/plain', buffer: Buffer.from(text) });

/** The ticket with no files, on its Files tab. */
async function filesTab(page: Page) {
  const state = await openShell(page, '/i/FT-2');
  await page.getByRole('tab', { name: 'Files 0' }).click();
  return state;
}

/** Drop files on an element, as a drag from the desktop does. */
async function drop(page: Page, on: Locator, name: string, text: string) {
  const dataTransfer = await page.evaluateHandle(
    ([n, t]) => {
      const d = new DataTransfer();
      d.items.add(new File([t!], n!, { type: 'text/plain' }));
      return d;
    },
    [name, text],
  );
  for (const type of ['dragenter', 'dragover', 'drop']) await on.dispatchEvent(type, { dataTransfer });
}

async function noSidewaysScroll(page: Page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1)).toBe(true);
}

const form = (page: Page) => page.locator('[data-new-ticket]');

async function newTicket(page: Page, subject: string) {
  const state = await openShell(page, '/views?kind=task');
  await page.getByRole('button', { name: 'New ticket' }).click();
  await form(page).getByRole('textbox', { name: /^Subject/ }).fill(subject);
  return state;
}

test('an .md file is added on the Files tab, read in place and removed', async ({ page }) => {
  const state = await filesTab(page);
  // the button opens the file picker
  const picking = page.waitForEvent('filechooser');
  await page.getByTestId('add-file').click();
  const picker = await picking;
  expect(picker.isMultiple()).toBe(true);
  await picker.setFiles(textFile('synthetic chat é.md', CHAT));
  const row = page.getByTestId('attachments').locator('li');
  await expect(row).toHaveCount(1);
  await expect(row).toContainText('synthetic chat é.md');
  await expect(row).toContainText(`${CHAT.length} bytes`);
  await expect(page.getByRole('tab', { name: 'Files 1' })).toBeVisible();
  await expect(page.getByTestId('uploads')).toHaveCount(0);
  // the bytes went up whole, then one attach command linked them
  const [[hash, sent]] = [...state.uploads] as [[string, { name: string; text: string }]];
  expect(sent.name).toBe('synthetic chat é.md');
  expect(sent.text).toBe(CHAT);
  expect(state.commands.find((c) => c.mode === 'plan')?.ops).toEqual([
    { op: 'attach', id: 'FT-2', blob: `blob:sha256:${hash}`, filename: 'synthetic chat é.md' },
  ]);
  // read in place as Markdown; markup in it stays words
  await row.getByRole('button', { name: 'Read synthetic chat é.md' }).click();
  const text = page.getByTestId('file-text');
  await expect(text.getByRole('heading', { name: 'Synthetic chat' })).toBeVisible();
  await expect(text.locator('strong')).toHaveText('One:');
  await expect(text).toContainText('<img src=x');
  await expect(text.locator('img')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await noSidewaysScroll(page);
  await row.getByRole('button', { name: 'Hide synthetic chat é.md' }).click();
  await expect(text).toHaveCount(0);
  // Remove asks first: no keeps it, yes takes it off
  const remove = row.getByRole('button', { name: 'Remove synthetic chat é.md' });
  page.once('dialog', (d) => void d.dismiss());
  await remove.click();
  await expect(row).toHaveCount(1);
  page.once('dialog', (d) => void d.accept());
  await remove.click();
  await expect(page.getByRole('tab', { name: 'Files 0' })).toBeVisible();
  await expect(page.getByRole('tabpanel')).toContainText('No files.');
});

test('a table in an .md file is drawn as a table; a wide one scrolls inside its own box', async ({ page }) => {
  await filesTab(page);
  const wide = Array.from({ length: 12 }, (_, i) => `column${i}`);
  const md = [
    'Cells:',
    '| Part | Count | Note |',
    '|:---|---:|:---:|',
    '| **Cell** | 4 | a \\| b |',
    '| Wire | 12 | one<br>two <b>x</b> |',
    '| Short |',
    'After the table.',
    '',
    'a | b is only words',
    '',
    `| ${wide.join(' | ')} |`,
    `|${wide.map(() => '---').join('|')}|`,
    `| ${wide.join(' | ')} |`,
    '',
    '```',
    '| not | a table |',
    '|---|---|',
    '```',
    '',
  ].join('\n');
  await page.getByTestId('file-input').setInputFiles(textFile('tables.md', md));
  await page.getByRole('button', { name: 'Read tables.md' }).click();
  const text = page.getByTestId('file-text');
  await expect(text.locator('table')).toHaveCount(2);
  const table = text.locator('table').first();
  await expect(table.locator('th')).toHaveText(['Part', 'Count', 'Note']);
  await expect(table.locator('tbody tr')).toHaveCount(3);
  await expect(table.locator('tbody tr').nth(0).locator('td')).toHaveText(['Cell', '4', 'a | b']);
  await expect(table.locator('strong')).toHaveText('Cell');
  await expect(table.locator('tbody tr').nth(2).locator('td')).toHaveText(['Short', '', '']);
  await expect(table.locator('td').nth(1)).toHaveCSS('text-align', 'right');
  await expect(table.locator('td').nth(2)).toHaveCSS('text-align', 'center');
  // <br> is a new line; any other markup stays words
  await expect(table.locator('br')).toHaveCount(1);
  await expect(table).toContainText('<b>x</b>');
  await expect(text.locator('p').filter({ hasText: 'After the table.' })).toBeVisible();
  await expect(text.locator('p').filter({ hasText: 'a | b is only words' })).toBeVisible();
  await expect(text.locator('pre')).toContainText('| not | a table |');
  const box = text.getByRole('region', { name: 'Table' }).nth(1);
  expect(await box.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
  await noSidewaysScroll(page);
});

test('files dropped on the ticket are added from any tab; markup is never offered to read', async ({ page }) => {
  await openShell(page, '/i/FT-2');
  await expect(page.getByTestId('item-id')).toHaveText('FT-2');
  await drop(page, page.getByTestId('item-detail'), 'synthetic page.html', '<h1>synthetic</h1>');
  const row = page.getByTestId('attachments').locator('li');
  await expect(row).toContainText('synthetic page.html');
  await expect(row.getByTestId('attachment-download')).toBeVisible();
  await expect(row.getByRole('button', { name: /^Read/ })).toHaveCount(0);
});

test('a file that fails says why, the others are added, and Try again adds it', async ({ page }) => {
  const state = await filesTab(page);
  state.uploadRefuse.push({ name: 'b.md', status: 507, error: 'store_full' });
  await page.getByTestId('file-input').setInputFiles([textFile('a.md', 'a'), textFile('b.md', 'b'), textFile('empty.md', '')]);
  await expect(page.getByRole('tab', { name: 'Files 1' })).toBeVisible();
  const waiting = page.getByTestId('uploads').locator('li');
  await expect(waiting).toHaveCount(2);
  await expect(waiting.filter({ hasText: 'b.md' })).toContainText('Not added. The file store is full.');
  const empty = waiting.filter({ hasText: 'empty.md' });
  await expect(empty).toContainText('Not added. It is empty.');
  await expect(empty.getByRole('button', { name: /^Try again/ })).toHaveCount(0);
  // a finger gets 44 px on a phone
  if ((page.viewportSize()?.width ?? 0) < 600) {
    for (const b of await page.getByRole('tabpanel').getByRole('button').all()) expect((await b.boundingBox())!.height).toBeGreaterThanOrEqual(44);
  }
  await noSidewaysScroll(page);
  await page.getByRole('button', { name: 'Try again: b.md' }).click();
  await expect(page.getByRole('tab', { name: 'Files 2' })).toBeVisible();
  await empty.getByRole('button', { name: 'Dismiss empty.md' }).click();
  await expect(page.getByTestId('uploads')).toHaveCount(0);
});

test('a ticket is created with its files', async ({ page }) => {
  const state = await newTicket(page, 'Keep the synthetic chat');
  const picking = page.waitForEvent('filechooser');
  await form(page).getByRole('button', { name: 'Add file' }).click();
  await (await picking).setFiles([textFile('chat.md', CHAT), textFile('wrong.md', 'x')]);
  await drop(page, form(page), 'more.txt', 'synthetic');
  const list = form(page).locator('[data-new-ticket-files] li');
  await expect(list).toHaveCount(3);
  await form(page).getByRole('button', { name: 'Remove wrong.md' }).click();
  await expect(list).toHaveCount(2);
  await noSidewaysScroll(page);
  // nothing leaves the device before Create
  expect(state.uploads.size).toBe(0);
  await form(page).getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(/\/i\/FT-\d+$/);
  await page.getByRole('tab', { name: 'Files 2' }).click();
  await expect(page.getByTestId('attachments').locator('li')).toHaveCount(2);
  await expect(page.getByTestId('attachments')).toContainText('chat.md');
});

test('a file that fails on Create keeps the one ticket and waits on its Files tab', async ({ page }) => {
  const state = await newTicket(page, 'Synthetic ticket with a late file');
  state.uploadRefuse.push({ name: 'late.md', status: 503, error: 'busy' });
  await form(page).locator('input[type="file"]').setInputFiles(textFile('late.md', 'late'));
  await form(page).getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(/\/i\/FT-\d+$/);
  // the ticket's page opens on its Files tab and says what was not added
  const left = page.getByTestId('uploads').locator('li');
  await expect(left).toContainText('Not added. The server is busy with other files.');
  await expect(page.getByRole('tab', { name: 'Files 0' })).toHaveAttribute('aria-selected', 'true');
  await left.getByRole('button', { name: 'Try again: late.md' }).click();
  await expect(page.getByRole('tab', { name: 'Files 1' })).toBeVisible();
  const creates = state.commands.filter((c) => c.mode === 'plan' && (c.ops as { op: string }[]).some((o) => o.op === 'create'));
  expect(creates).toHaveLength(1);
});

test('Try again after a lost attach answer finds the file on the ticket and adds no second one', async ({ page }) => {
  const state = await filesTab(page);
  state.loseAnswer.add('attach');
  await page.getByTestId('file-input').setInputFiles(textFile('once.md', 'once'));
  await page.getByRole('button', { name: 'Try again: once.md' }).click();
  await expect(page.getByTestId('uploads')).toHaveCount(0);
  await expect(page.getByRole('tab', { name: 'Files 1' })).toBeVisible();
  await expect(page.getByTestId('attachments').locator('li')).toHaveCount(1);
  await expect(page.getByTestId('attachments')).toContainText('once.md');
  const attaches = state.commands.filter((c) => c.mode === 'plan' && (c.ops as { op: string }[]).some((o) => o.op === 'attach'));
  expect(attaches).toHaveLength(1);
  expect(state.uploads.size).toBe(1);
});

test('a file removed after a lost attach answer can be added again (FT-1524)', async ({ page }) => {
  const state = await filesTab(page);
  state.loseAnswer.add('attach');
  page.on('dialog', (d) => void d.accept());
  await page.getByTestId('file-input').setInputFiles(textFile('again.md', 'again'));
  await page.getByRole('button', { name: 'Try again: again.md' }).click();
  await expect(page.getByTestId('uploads')).toHaveCount(0);
  await page.getByRole('button', { name: 'Remove again.md' }).click();
  await expect(page.getByRole('tab', { name: 'Files 0' })).toBeVisible();
  await page.getByTestId('file-input').setInputFiles(textFile('again.md', 'again'));
  await expect(page.getByTestId('attachments').locator('li')).toHaveCount(1);
  const attaches = state.commands.filter((c) => c.mode === 'plan' && (c.ops as { op: string }[]).some((o) => o.op === 'attach'));
  expect(attaches).toHaveLength(2);
});

test('leaving the form while its files upload moves nobody later; the files still arrive', async ({ page }) => {
  const state = await newTicket(page, 'Synthetic ticket left early');
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  await page.route('**/api/v1/upload', async (r) => {
    await held;
    await r.fallback();
  });
  await form(page).locator('input[type="file"]').setInputFiles(textFile('slow.md', 'slow'));
  const sent = page.waitForRequest('**/api/v1/upload');
  await form(page).getByRole('button', { name: 'Create' }).click();
  await sent;
  // off to another screen inside the app, as the menu does
  page.on('dialog', (d) => void d.accept());
  await page.evaluate(() => {
    history.pushState({}, '', '/settings');
    dispatchEvent(new PopStateEvent('popstate', { state: {} }));
  });
  await expect(form(page)).toHaveCount(0);
  release();
  const made = () => Object.values(state.detail as Record<string, { title: string; attachments?: { filename: string }[] }>).find((d) => d.title === 'Synthetic ticket left early');
  await expect.poll(() => made()?.attachments?.map((a) => a.filename)).toEqual(['slow.md']);
  // long enough for the old jump to have shown
  await page.waitForTimeout(500);
  await expect(page).toHaveURL(/\/settings$/);
});

test('a forgotten file is listed by name, with no link and nothing to read', async ({ page }) => {
  const state = await openShell(page, '/');
  const detail = state.detail as Record<string, { attachments?: object[] }>;
  detail['FT-2']!.attachments = [
    {
      link: 'LK-40',
      hash: 'f'.repeat(64),
      filename: 'synthetic scan.pdf',
      caption: null,
      size: 2048,
      mime: 'application/pdf',
      inline: false,
      forgotten: { at: Date.UTC(2027, 0, 15, 12) },
    },
  ];
  await page.goto('/i/FT-2');
  await page.getByRole('tab', { name: 'Files 1' }).click();
  const row = page.getByTestId('attachments').locator('li');
  await expect(row).toContainText('synthetic scan.pdf');
  await expect(row.getByTestId('attachment-forgotten')).toContainText('Forgotten by Flynn on');
  await expect(row.getByRole('link')).toHaveCount(0);
  await expect(row.getByRole('button', { name: 'Read this for me' })).toHaveCount(0);
});
