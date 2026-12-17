import { defineConfig, devices } from '@playwright/test';

// The built shell (dist/) is served by scripts/serve-dist.mjs with the same
// security headers Caddy sends. Four projects: Chromium and WebKit, each at
// 1440 px (desktop sidebar) and 390 px (phone bottom bar).
const desktop = { width: 1440, height: 900 };
const phone = { width: 390, height: 844 };

export default defineConfig({
  testDir: 'e2e',
  fullyParallel: true,
  forbidOnly: true,
  // one retry in CI: a test that fails and then passes is reported as flaky
  // (the JSON report; the flaky job in web.yml files it), never hidden
  retries: process.env.CI ? 1 : 0,
  reporter: [
    ['list'],
    ['html', { outputFolder: 'e2e-report', open: 'never' }],
    ['json', { outputFile: 'e2e-results.json' }],
  ],
  // 'block': page.route() cannot see requests of a page a service worker
  // controls (WebKit), so the app's own worker is off except in offline.spec.ts
  use: { baseURL: 'http://127.0.0.1:4173', trace: 'on-first-retry', serviceWorkers: 'block' },
  webServer: {
    command: 'node scripts/serve-dist.mjs --port 4173',
    url: 'http://127.0.0.1:4173/api/v1/health',
    reuseExistingServer: !process.env.CI,
  },
  projects: [
    // File names say where a spec runs: *.phone.spec.ts only at 390 px,
    // *.desktop.spec.ts only at 1440 px, *.chromium.spec.ts only on Chromium
    // (the virtual authenticator is a DevTools feature).
    {
      name: 'chromium-1440',
      testIgnore: /\.phone\.spec/,
      use: { ...devices['Desktop Chrome'], viewport: desktop },
    },
    {
      name: 'chromium-390',
      testIgnore: /\.desktop\.spec|board-drag/,
      use: { ...devices['Desktop Chrome'], viewport: phone, isMobile: true, hasTouch: true },
    },
    // the offline test needs a service worker it can control; it runs on Chromium
    { name: 'webkit-1440', testIgnore: /offline|\.phone\.spec|\.chromium\.spec/, use: { ...devices['Desktop Safari'], viewport: desktop } },
    {
      name: 'webkit-390',
      testIgnore: /offline|\.desktop\.spec|\.chromium\.spec/,
      use: { ...devices['Desktop Safari'], viewport: phone, isMobile: true, hasTouch: true },
    },
  ],
});
