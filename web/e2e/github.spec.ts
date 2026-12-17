import { expect, openShell, test } from './fixtures';

// The GitHub screen against a mocked /api/v1/github. All values are synthetic.

const NOW = 1_760_000_000_000;

const app = {
  repo: 'example/app',
  name: 'app',
  team: 'core',
  main: 'main',
  main_state: 'green',
  main_red: [],
  polled_age_s: 40,
  error: null,
  runs: { running: 2, queued: 1 },
  jobs: [{ workflow: 'ci', job: 'test', branch: 'feature-x', runner: 'runner-1', started_age_s: 90 }],
  open_prs: [
    { pr: 12, title: 'Synthetic change <b>bold</b> [x](https://evil.example.test)', draft: false, updated_age_s: 7200 },
    { pr: 9, title: 'Second synthetic change', draft: true, updated_age_s: null },
  ],
  open_prs_total: 2,
};

const lab = {
  ...app,
  repo: 'example/lab',
  name: 'lab',
  team: 'side',
  main_state: 'red',
  main_red: ['ci', 'nightly'],
  runs: { running: 0, queued: 0 },
  jobs: [],
  open_prs: [],
  open_prs_total: 0,
};

const fresh = {
  configured: true,
  reported: true,
  stale: false,
  stale_after_s: 600,
  now_ms: NOW,
  age_s: 40,
  source: 'GitHub, observed by PERISCOPE (titles are outside text)',
  provenance: 'outside',
  // the server sends red mains first
  repos: [lab, app],
  errors: [],
};

test('not set up: it says so and shows nothing else', async ({ page }) => {
  await openShell(page, '/github');
  await expect(page.getByRole('heading', { name: 'GitHub', level: 1 })).toBeVisible();
  await expect(page.getByText('GitHub status is not set up on this server.')).toBeVisible();
  await expect(page.locator('[data-repo]')).toHaveCount(0);
});

test('it is reached from All screens with one entry', async ({ page }) => {
  await openShell(page, '/more', { github: fresh });
  await expect(page.getByRole('button', { name: /^GitHub/ })).toHaveCount(1);
  await page.getByRole('button', { name: /^GitHub/ }).click();
  await expect(page).toHaveURL(/\/github$/);
  await expect(page.locator('[data-repo]')).toHaveCount(2);
});

test('red main comes first, PRs are plain text labelled outside, links are built from repo and number', async ({ page }) => {
  const state = await openShell(page, '/github', { github: fresh });
  const repos = page.locator('[data-repo]');
  await expect(repos).toHaveCount(2);
  await expect(repos.nth(0)).toHaveAttribute('data-repo', 'example/lab');
  await expect(repos.nth(0)).toHaveAttribute('data-main', 'red');
  await expect(repos.nth(0)).toContainText('Main is red');
  await expect(repos.nth(0)).toContainText('Failing on main: ci, nightly');
  await expect(repos.nth(1)).toContainText('Main is green');
  await expect(repos.nth(1)).toContainText('2 running, 1 queued');
  await expect(repos.nth(1)).toContainText('ci: test');

  // the outside label is visible, and the title is text, not markup
  await expect(page.locator('[data-outside-label]')).toBeVisible();
  await expect(page.locator('[data-outside-label]')).toContainText('Outside text');
  const title = page.locator('[data-pr="12"] [data-outside]');
  await expect(title).toHaveText('Synthetic change <b>bold</b> [x](https://evil.example.test)');
  await expect(page.locator('[data-pr="12"] b')).toHaveCount(0);
  await expect(page.locator('[data-pr="12"]')).toContainText('updated 2 h ago');
  await expect(page.locator('[data-pr="9"]')).toContainText('Draft');
  await expect(page.locator('[data-pr="9"]')).toContainText('age unknown');

  // links: plain https anchors from repo and number only
  const hrefs = await page.locator('main a[href]').evaluateAll((as) =>
    as.map((a) => ({
      href: (a as HTMLAnchorElement).href,
      rel: a.getAttribute('rel'),
      target: a.getAttribute('target'),
    })),
  );
  const external = hrefs.filter((h) => h.href.startsWith('http') && !h.href.startsWith('http://localhost'));
  expect(external.map((h) => h.href).sort()).toEqual(
    [
      'https://github.com/example/app',
      'https://github.com/example/app/actions',
      'https://github.com/example/app/pull/12',
      'https://github.com/example/app/pull/9',
      'https://github.com/example/lab',
      'https://github.com/example/lab/actions',
    ].sort(),
  );
  for (const h of external) expect(h.rel).toBe('noopener noreferrer');
  // nothing in a title became a link
  expect(hrefs.some((h) => h.href.includes('evil.example.test'))).toBe(false);

  // read only: the page only ever asked for GET /github
  expect(state.calls.filter((c) => c.includes('github'))).toEqual(
    expect.arrayContaining(['GET /github']),
  );
  expect(state.calls.some((c) => c.startsWith('POST') && c.includes('github'))).toBe(false);
});

test('controls are at least 44px tall', async ({ page }) => {
  await openShell(page, '/github', { github: fresh });
  await expect(page.locator('[data-repo]')).toHaveCount(2);
  const boxes = await page.locator('main a.out, main button').evaluateAll((els) =>
    els.map((e) => e.getBoundingClientRect().height),
  );
  expect(boxes.length).toBeGreaterThan(0);
  for (const h of boxes) expect(h).toBeGreaterThanOrEqual(44);
});

test('a stale answer is marked old with its real age and is never hidden', async ({ page }) => {
  await openShell(page, '/github', {
    github: { ...fresh, stale: true, age_s: 7200 },
  });
  const line = page.locator('.observed');
  await expect(line).toHaveAttribute('data-stale', 'true');
  await expect(line).toContainText('Old.');
  await expect(line).toContainText('2 h ago');
  await expect(line).toContainText('not reported lately');
  // the old data is still there to read
  await expect(page.locator('[data-repo]')).toHaveCount(2);
});

test('PERISCOPE has not reported: plain stale state, no invented rows', async ({ page }) => {
  await openShell(page, '/github', {
    github: { configured: true, reported: false, stale: true, stale_after_s: 600, age_s: null, now_ms: NOW, repos: [], errors: [] },
  });
  await expect(page.getByText('PERISCOPE has not reported yet')).toBeVisible();
  await expect(page.locator('[data-repo]')).toHaveCount(0);
});

test('read problems are shown as passed from the server', async ({ page }) => {
  await openShell(page, '/github', {
    github: {
      ...fresh,
      repos: [{ ...app, error: 'rate limited' }],
      errors: [{ repo: 'app', error: 'rate limited' }],
    },
  });
  await expect(page.getByRole('region', { name: 'Problems reading GitHub' })).toContainText('rate limited');
  await expect(page.locator('[data-repo="example/app"]')).toContainText('Last look failed: rate limited');
});

test('a server failure on the first ask says so and can try again', async ({ page }) => {
  await openShell(page, '/github', { githubStatus: 500, github: { error: 'internal' } });
  await expect(page.getByText('GitHub status is not available right now.')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Try again' })).toBeVisible();
  await expect(page.locator('[data-repo]')).toHaveCount(0);
});

test('a repo name that is not owner/name gets no link', async ({ page }) => {
  await openShell(page, '/github', {
    github: { ...fresh, repos: [{ ...app, repo: 'javascript:alert(1)', open_prs: [], open_prs_total: 0 }] },
  });
  await expect(page.locator('main a[href*="javascript"]')).toHaveCount(0);
  await expect(page.locator('main a.out')).toHaveCount(0);
});
