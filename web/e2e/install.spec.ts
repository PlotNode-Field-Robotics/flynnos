import { expect, test } from './fixtures';

// FT-257 (the web part): what an iPhone needs to install the app to the Home
// Screen and open it full screen. The Face ID enrolment itself is Flynn's step.
test('the page links a manifest and an Apple touch icon; the manifest says standalone', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('link[rel="manifest"]')).toHaveAttribute('href', '/manifest.webmanifest');
  await expect(page.locator('link[rel="apple-touch-icon"]')).toHaveAttribute('href', '/apple-touch-icon.png');
  await expect(page.locator('meta[name="apple-mobile-web-app-capable"]')).toHaveAttribute('content', 'yes');
  await expect(page.locator('meta[name="viewport"]')).toHaveAttribute('content', /viewport-fit=cover/);

  const res = await page.request.get('/manifest.webmanifest');
  expect(res.status()).toBe(200);
  const m = (await res.json()) as {
    display: string;
    start_url: string;
    scope: string;
    id?: string;
    icons: { src: string; sizes: string; type: string; purpose?: string }[];
  };
  expect(m.display).toBe('standalone');
  expect(m.start_url).toBe('/');
  expect(m.id).toBe('/');
  // enrolling must stay inside the installed app's scope
  expect('/enrol'.startsWith(m.scope)).toBe(true);
  expect(m.icons.map((i) => i.sizes)).toEqual(expect.arrayContaining(['192x192', '512x512']));
  expect(m.icons.some((i) => i.purpose === 'maskable')).toBe(true);
  for (const icon of [...m.icons.map((i) => i.src), '/apple-touch-icon.png']) {
    const r = await page.request.get(icon);
    expect(r.status(), icon).toBe(200);
    expect(r.headers()['content-type'], icon).toContain('image/png');
  }
});
