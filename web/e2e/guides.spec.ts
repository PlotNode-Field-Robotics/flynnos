import { readdirSync, readFileSync } from 'node:fs';
import { expect, openShell, test } from './fixtures';

// Guides (/guides, FT-1038): bench-instrument setups drawn over the panel
// picture. The steps ship with the app (web/src/guides/*.json); nothing here
// is asked of the server.

test('the list shows the OWON guide and opens it', async ({ page }) => {
  const state = await openShell(page, '/guides');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Guides');
  await page.locator('[data-guide="owon-xdm1241"]').click();
  await expect(page).toHaveURL(/\/guides\?g=owon-xdm1241$/);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('OWON XDM1241 meter guide');
  expect(state.calls.filter((c) => c.includes('guide'))).toEqual([]);
});

test('a test walks step by step, lights the spot and wakes the meter after power', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=resistance');
  const card = page.getByTestId('card');
  await expect(card.getByTestId('stepno')).toHaveText(/^Step 1 of \d+$/);
  await expect(card).toContainText('Safety.');
  // step 1 is about the back panel: the picture is the back, its sockets lit
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'rear');
  await expect(page.locator('.spot.on')).toHaveCount(2);
  // walk to the power step, then the auto power-off step follows it
  for (let i = 0; i < 4; i++) await card.getByRole('button', { name: 'Next' }).click();
  await expect(card.getByTestId('steptext')).toContainText('round power button');
  await card.getByRole('button', { name: 'Next' }).click();
  await expect(card.getByTestId('steptext')).toContainText('turns itself off');
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'front');
  await expect(page.locator('[data-spot="pwr"]')).toHaveClass(/\bon\b/);
});

test('every test has the auto power-off step right after power', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241');
  const buttons = page.getByTestId('tests').getByRole('button');
  const n = await buttons.count();
  expect(n).toBe(10);
  for (let t = 0; t < n; t++) {
    await buttons.nth(t).click();
    const card = page.getByTestId('card');
    let found = false;
    for (let i = 0; i < 30; i++) {
      const text = (await card.getByTestId('steptext').textContent()) ?? '';
      if (text.includes('round power button')) {
        await card.getByRole('button', { name: 'Next' }).click();
        await expect(card.getByTestId('steptext')).toContainText('turns itself off');
        found = true;
        break;
      }
      if ((await card.getByRole('button', { name: 'Start over' }).count()) > 0) break;
      await card.getByRole('button', { name: 'Next' }).click();
    }
    expect(found, `test ${t}`).toBe(true);
  }
});

test('a typed reading gets a verdict, and the place survives a reload', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=resistance');
  const card = page.getByTestId('card');
  while (!(await card.locator('input').count())) await card.getByRole('button', { name: 'Next' }).click();
  await card.locator('input').fill('1.0002');
  await expect(card.getByTestId('verdict')).toHaveText(/^Pass/);
  await card.locator('input').fill('1.2');
  await expect(card.getByTestId('verdict')).toHaveText(/^Outside/);
  const where = await card.getByTestId('stepno').textContent();
  await page.reload();
  await expect(page.getByTestId('card').getByTestId('stepno')).toHaveText(where ?? '');
  await expect(page.getByTestId('card').locator('input')).toHaveValue('1.2');
});

test('explore names a tapped key, and the side switch shows the back', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=dcv');
  await page.getByRole('button', { name: 'Explore' }).click();
  // explore starts on the side the step was on (step 1 of DC voltage is the back)
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'rear');
  await page.getByRole('group', { name: 'Side' }).getByRole('button', { name: 'Front' }).click();
  await page.locator('[data-spot="com"]').click();
  await expect(page.getByTestId('info')).toContainText('COM jack (black)');
  await page.getByRole('group', { name: 'Side' }).getByRole('button', { name: 'Back' }).click();
  await expect(page.getByTestId('stage')).toHaveAttribute('data-side', 'rear');
  await page.locator('[data-spot="usbb"]').click();
  await expect(page.getByTestId('info')).toContainText('Communication interface');
});

test('the picture fits the page width, with no sideways scroll', async ({ page }) => {
  await openShell(page, '/guides?g=owon-xdm1241&t=resistance');
  await expect(page.locator('.spot.on').first()).toBeVisible();
  const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(over).toBeLessThanOrEqual(1);
  for (const b of await page.getByTestId('card').getByRole('button').all()) {
    expect((await b.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
  }
});

test('an unknown guide says so and lists the guides', async ({ page }) => {
  await openShell(page, '/guides?g=nope');
  await expect(page.getByRole('alert')).toContainText('No guide by that name');
  await expect(page.locator('[data-guide="owon-xdm1241"]')).toBeVisible();
});

// ---- every guide file: steps point at spots that exist, on the side they draw ----


interface RawStep {
  side: string;
  spots: string[];
  check?: { id: string };
}
interface RawGuide {
  id: string;
  short: string;
  sides: Record<string, { image: string }>;
  spots: Record<string, { side: string; box: number[] }>;
  common: Record<string, RawStep>;
  tests: { id: string; steps: (RawStep | string)[] }[];
  summary?: { test: string; text: string };
}

const DIR = new URL('../src/guides/', import.meta.url);
const FILES = readdirSync(DIR).filter((f) => f.endsWith('.json'));

test('every guide file is consistent', () => {
  expect(FILES.length).toBeGreaterThanOrEqual(4);
  const names = readdirSync(DIR);
  for (const f of FILES) {
    const g = JSON.parse(readFileSync(new URL(f, DIR), 'utf8')) as RawGuide;
    expect(`${g.id}.json`, f).toBe(f);
    expect(g.short.length, f).toBeGreaterThan(0);
    for (const s of Object.values(g.sides)) expect(names, `${f}: ${s.image}`).toContain(s.image);
    for (const [id, sp] of Object.entries(g.spots)) {
      expect(Object.keys(g.sides), `${f}: spot ${id}`).toContain(sp.side);
      const [l = -1, t = -1, w = -1, h = -1] = sp.box;
      expect(l >= 0 && t >= 0 && w > 0 && h > 0 && l + w <= 100.5 && t + h <= 100.5, `${f}: spot ${id} box`).toBe(true);
    }
    const checks: string[] = [];
    for (const t of g.tests) {
      for (const raw of t.steps) {
        const st = typeof raw === 'string' ? g.common[raw] : raw;
        expect(st, `${f}/${t.id}: shared step ${String(raw)}`).toBeTruthy();
        for (const id of st!.spots) expect(g.spots[id]?.side, `${f}/${t.id}: spot ${id}`).toBe(st!.side);
        if (st!.check && t.id === g.summary?.test) checks.push(st!.check.id);
      }
    }
    for (const m of g.summary?.text.matchAll(/\{([a-z0-9_-]+)\}/g) ?? []) expect(checks, `${f}: summary {${m[1]}}`).toContain(m[1]);
  }
});

test('the SAW 9 guides open and walk', async ({ page }) => {
  await openShell(page, '/guides');
  for (const id of ['pd-trigger', 'km003c', 'saw9-bench', 'owon-xdm1241']) await expect(page.locator(`[data-guide="${id}"]`)).toBeVisible();
  await page.goto('/guides?g=pd-trigger&t=set9');
  const card = page.getByTestId('card');
  await expect(card).toContainText('12 V is the SAW limit');
  await card.getByRole('button', { name: 'Next' }).click();
  await card.getByRole('button', { name: 'Next' }).click();
  await expect(card.getByTestId('steptext')).toContainText('switch 1 to ON');
  await expect(page.locator('[data-spot="sw1"]')).toHaveClass(/\bon\b/);
  await page.goto('/guides?g=km003c&t=noread');
  await expect(page.getByTestId('card')).toContainText('Unplug the HID cable');
  await expect(page.locator('[data-test="noread"]')).toHaveAttribute('aria-pressed', 'true');
  await page.goto('/guides?g=saw9-bench&t=setup');
  const bench = page.getByTestId('card');
  while (!((await bench.getByTestId('steptext').textContent()) ?? '').includes('Polarity check')) await bench.getByRole('button', { name: 'Next' }).click();
  await bench.locator('input').fill('-9.01');
  await expect(bench.getByTestId('verdict')).toContainText('wires are swapped');
  await bench.locator('input').fill('9.02');
  await expect(bench.getByTestId('verdict')).toHaveText(/^Pass/);
  // one side only: no Front/Back switch in explore
  await page.getByRole('button', { name: 'Explore' }).click();
  await expect(page.getByRole('group', { name: 'Side' })).toHaveCount(0);
  await page.locator('[data-spot="barrel"]').click();
  await expect(page.getByTestId('info')).toContainText('centre pin must be +');
});

test('a guide with one test says "1 test" (FT-1677)', async ({ page }) => {
  await openShell(page, '/guides');
  await expect(page.locator('[data-guide="saw9-bench"]')).toContainText('1 test: Bench setup');
});
