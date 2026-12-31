import { expect, openShell, test } from './fixtures';

// The GEM screen against a mocked /api/v1/gem. All pages are synthetic; the
// real route and its refusals are tested in Rust (crates/flynnos-portal-api).

const WIDE = { width: 1440, height: 900 };
const PHONE = { width: 390, height: 844 };
type Page = Parameters<typeof openShell>[0];
const fold = (page: Page, name: string) => page.getByRole('navigation', { name: 'GEM pages' }).getByRole('button', { name });

test('the list starts folded, each section with its number of pages', async ({ page }) => {
  await openShell(page, '/help');
  await expect(page.getByTestId('help-count')).toHaveText('5 pages');
  const nav = page.getByRole('navigation', { name: 'GEM pages' });
  await expect(nav.getByRole('heading', { level: 2 })).toHaveText([/Portal screens\s*1/, /Records\s*2/, /Terminal\s*1/, /For agents\s*1/]);
  await expect(nav.getByRole('link')).toHaveCount(0);
});

test('sections and their groups open with an arrow, and the device remembers', async ({ page }) => {
  await openShell(page, '/help');
  await fold(page, 'Records').click();
  await expect(page.getByRole('link', { name: /Demo thing/ })).toContainText('A synthetic record');
  await expect(page.getByRole('link', { name: /Demo blank/ })).toContainText('Not written yet');
  // a part of a bigger page is not a row of its own
  await expect(page.getByRole('link', { name: /demo_thing\.ready/ })).toHaveCount(0);
  await fold(page, 'Terminal').click();
  await expect(page.getByRole('link', { name: /demo run/ })).toHaveCount(0);
  await fold(page, 'Commands, one by one').click();
  await expect(page.getByRole('link', { name: /demo run/ })).toBeVisible();

  await page.reload();
  await expect(page.getByRole('link', { name: /demo run/ })).toBeVisible();
  await page.getByRole('button', { name: 'Collapse all' }).click();
  await expect(page.getByRole('navigation', { name: 'GEM pages' }).getByRole('link')).toHaveCount(0);
});

test('finding a page opens the sections with a match, and clearing puts the list back', async ({ page }) => {
  await openShell(page, '/help');
  await fold(page, 'Records').click();
  const box = page.getByRole('searchbox', { name: 'Find a page' });
  await box.fill('sample');
  await expect(page.getByTestId('help-count')).toHaveText('1 found');
  await expect(page.getByRole('link', { name: /sample/ })).toBeVisible();
  await expect(fold(page, 'Records')).toHaveCount(0);
  // a part is found by its own name
  await box.fill('demo_thing.gone');
  await expect(page.getByRole('link', { name: /demo_thing\.gone/ })).toBeVisible();
  await box.fill('zzz-nothing');
  await expect(page.getByText('No page matches that.')).toBeVisible();
  await box.fill('');
  await expect(fold(page, 'Records')).toHaveAttribute('aria-expanded', 'true');
  await expect(fold(page, 'For agents')).toHaveAttribute('aria-expanded', 'false');
});

test('a word that is only in the text finds the page, shows the line and opens there', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/help');
  const box = page.getByRole('searchbox', { name: 'Find a page' });
  await box.fill('brass');
  await expect(page.getByTestId('help-count')).toHaveText('1 found');
  const row = page.getByRole('link', { name: /Demo thing/ });
  await expect(row).toContainText('Keep the brass lantern');
  await expect(row.locator('mark')).toHaveText('brass');
  await row.click();
  const line = page.getByTestId('help-body').locator('p', { hasText: 'brass lantern' });
  await expect(line).toBeInViewport();
  await expect(line).toHaveClass(/found/);
  // the address keeps the spot
  await page.reload();
  await expect(line).toBeInViewport();
});

test('Enter in the find box opens the best answer', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/help');
  const box = page.getByRole('searchbox', { name: 'Find a page' });
  await box.fill('sample');
  await expect(page.getByRole('link', { name: /sample/ })).toBeVisible();
  await box.press('Enter');
  await expect(page).toHaveURL(/\/help\?p=mcp-tool\/sample/);
});

test('when the text cannot be searched, names still are', async ({ page }) => {
  await openShell(page, '/help', { gemSearchFails: true });
  await page.getByRole('searchbox', { name: 'Find a page' }).fill('sample');
  await expect(page.getByRole('link', { name: /sample/ })).toBeVisible();
  await expect(page.getByText('Only names were searched')).toBeVisible();
});

test('a page opened by its address is in view in the list', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 480 });
  await openShell(page, '/help?p=mcp-tool/sample');
  await expect(page.getByRole('navigation', { name: 'GEM pages' }).getByRole('link', { name: /sample/ })).toBeInViewport();
});

test('a page opens as safe Markdown, in the address', async ({ page }) => {
  await openShell(page, '/help?p=cli/demo-run');
  const body = page.getByTestId('help-body');
  await expect(body.locator('strong')).toHaveText('synthetic');
  await expect(body.locator('code')).toHaveText('--fast');
  await expect(body.locator('li')).toHaveCount(2);
  // markup in the text stays characters
  await expect(body.locator('script')).toHaveCount(0);
  await expect(body).toContainText('<script>');
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test('on a computer the list stays beside the page, and its section is lit', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/help?p=web-screen/demo-screen');
  const row = page.getByRole('link', { name: /Demo screen/ });
  await expect(row).toHaveAttribute('aria-current', 'page');
  await expect(page.locator('h2.here')).toContainText('Portal screens');
  // a link in the text opens the other page here, and lights its section
  await page.getByRole('link', { name: 'the thing' }).click();
  await expect(page).toHaveURL(/\/help\?p=item-kind\/demo_thing$/);
  await expect(page.getByRole('heading', { name: 'Demo thing', level: 1 })).toBeVisible();
  await expect(page.locator('h2.here')).toContainText('Records');
  // Collapse all keeps the section you are in
  await page.getByRole('button', { name: 'Collapse all' }).click();
  await expect(page.getByRole('link', { name: /Demo thing/ })).toBeVisible();
  await expect(row).toHaveCount(0);
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Demo screen', level: 1 })).toBeVisible();
});

test('the name of a part opens its page at that part', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/help?p=status/demo_thing.gone');
  await expect(page.getByRole('heading', { name: 'Demo thing', level: 1 })).toHaveCount(1);
  await expect(page.getByTestId('help-body').getByRole('heading', { name: 'gone' })).toBeInViewport();
  // and so does "On this page"
  const side = page.getByRole('complementary', { name: 'On this page' });
  await side.getByRole('button', { name: 'Fields' }).click();
  await expect(page.getByTestId('help-body').getByRole('heading', { name: 'Fields' })).toBeInViewport();
  await page.getByRole('button', { name: 'On this page' }).click();
  await expect(side).toHaveCount(0);
});

test('the line beside the list moves with the keys, and the width is kept', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/help');
  const line = page.getByRole('separator', { name: 'Resize the page list' });
  await expect(line).toHaveAttribute('aria-valuenow', '340');
  await line.focus();
  await page.keyboard.press('ArrowRight');
  await expect(line).toHaveAttribute('aria-valuenow', '356');
  await page.reload();
  await expect(line).toHaveAttribute('aria-valuenow', '356');
});

test('on a phone it is the list, then the page, then back', async ({ page }) => {
  await page.setViewportSize(PHONE);
  await openShell(page, '/help');
  await fold(page, 'Records').click();
  await page.getByRole('link', { name: /Demo thing/ }).click();
  await expect(page.getByRole('heading', { name: 'Demo thing', level: 1 })).toBeVisible();
  await expect(page.getByRole('navigation', { name: 'GEM pages' })).toHaveCount(0);
  await page.getByText('On this page').click();
  await page.getByRole('button', { name: 'gone' }).click();
  await expect(page.getByTestId('help-body').getByRole('heading', { name: 'gone' })).toBeInViewport();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.goBack();
  await expect(page.getByRole('link', { name: 'Demo thing A synthetic record' })).toBeVisible();
  // and the page is among the ones opened last, above the list
  await expect(page.getByRole('link', { name: 'Demo thing Records' })).toBeVisible();
});

test('each part of a page is in a box of its own, with a dot before a status', async ({ page }) => {
  await openShell(page, '/help?p=item-kind/demo_thing');
  const body = page.getByTestId('help-body');
  await expect(body.locator('section.box > h3')).toHaveText(['Fields', 'Statuses']);
  await expect(body.locator('section.box').nth(1).locator('.part h4')).toHaveText(['ready', 'gone']);
  await expect(body.locator('.part h4 .dot')).toHaveCount(2);
});

test('"On this page" lights the part being read', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/help?p=item-kind/demo_thing');
  const side = page.getByRole('complementary', { name: 'On this page' });
  await side.getByRole('button', { name: 'gone' }).click();
  await expect(side.locator('[aria-current]')).toHaveText('gone');
  await page.locator('article.doc').evaluate((el) => new Promise((r) => setTimeout(r, 300)).then(() => el.scrollTo(0, 300)));
  await expect(side.locator('[aria-current]')).toHaveText('Fields');
});

test('the front page has the sections, the pages opened last, and a big search box', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/help?p=item-kind/demo_thing');
  await page.getByRole('link', { name: 'GEM', exact: true }).last().click();
  const front = page.getByTestId('gem-front');
  await expect(front.getByRole('link', { name: /Demo thing/ })).toBeVisible();
  await front.getByRole('button', { name: /Terminal/ }).click();
  await expect(fold(page, 'Terminal')).toHaveAttribute('aria-expanded', 'true');
  await front.getByRole('searchbox', { name: 'Search every page' }).fill('brass');
  await front.getByRole('link', { name: /Demo thing/ }).click();
  await expect(page.getByTestId('help-body').locator('.found')).toContainText('brass lantern');
  // GEM in the menu goes back to the front page
  await page.locator('[data-menu="gem"]').first().click();
  await expect(front).toBeVisible();
});

test('the ? opens the page of the screen you are on', async ({ page }) => {
  for (const [at, id] of [
    ['/', 'web-screen/home'],
    ['/views?kind=task', 'web-screen/views'],
    ['/views?kind=article', 'web-screen/views'],
    ['/codex', 'web-screen/codex'],
    ['/settings', 'web-screen/settings'],
    ['/help', 'web-screen/help'],
  ]) {
    await openShell(page, at);
    await page.getByTestId('top-help').click();
    await expect(page).toHaveURL(new RegExp(`/help\\?p=${id}$`));
  }
});

test('the ? asks first when a new ticket has something typed', async ({ page }) => {
  await page.setViewportSize(WIDE);
  await openShell(page, '/views?kind=task');
  await page.getByRole('button', { name: 'New ticket' }).click();
  await page.getByRole('textbox', { name: /Subject/ }).fill('Half a thought');
  page.once('dialog', (d) => void d.dismiss());
  await page.getByTestId('top-help').click();
  await expect(page.getByRole('textbox', { name: /Subject/ })).toHaveValue('Half a thought');
});

test('a page address that names nothing says so', async ({ page }) => {
  await openShell(page, '/help?p=cli/no-such-page');
  await expect(page.getByRole('heading', { name: 'No such page' })).toBeVisible();
});

test('GEM is reachable from All screens', async ({ page }) => {
  await openShell(page, '/more');
  await page.getByRole('button', { name: /^Help/ }).click();
  await expect(page).toHaveURL(/\/help$/);
  await expect(page.getByTestId('help-count')).toBeVisible();
});

test('a page about a screen links to the screen (FT-1677)', async ({ page }) => {
  const about = { kind: 'web-screen', slug: 'categories', id: 'categories', summary: 'A synthetic page', stub: false, body: '# categories\n\nAddress: `/categories`\n' };
  await openShell(page, '/help?p=web-screen/categories', { gem: [about] });
  const link = page.getByRole('link', { name: 'Open Categories' });
  await expect(link).toHaveAttribute('href', '/categories');
  await link.click();
  await expect(page).toHaveURL(/\/categories$/);
  await expect(page.getByRole('heading', { name: 'Categories', level: 1 }).last()).toBeVisible();
});
