# Web dependency budget (M7)

Rules, in force from the first commit:

- `package-lock.json` is committed. CI and the release build run `npm ci --ignore-scripts`: from the lockfile only, and no package runs code at install. `.npmrc` makes a plain `npm install` do the same.
- Every direct package is listed here with the reason it exists. A new package, or a new reason, changes this file in the same PR, and the reviewer reads the list.
- Nothing is in `dependencies`: the app is bundled, so every package is a build-time tool and none of them ships. What ships is `dist/`, which the privacy gate and the CSP test read.
- Actions that build the web app are pinned by commit sha. Builds are attested with the release and verified on ARCADE before install.
- OSV and `npm audit` run beside `cargo deny` (`web.yml`, report only). No cool-down on updates: Dependabot proposes, CI decides.

## Direct packages

| package | why | ships? |
|---|---|---|
| `svelte` | The UI compiler and its small runtime (about 20 KB gzipped for the whole app). The reason for the choice is in `README.md`. | the runtime part, bundled |
| `vite` | The bundler and dev server. | no |
| `@sveltejs/vite-plugin-svelte` | Lets Vite compile `.svelte` files. | no |
| `typescript` | Type checking (pinned to 6.x: `typescript-eslint` and `svelte-check` do not yet accept 7). | no |
| `svelte-check` | Type and accessibility checking of `.svelte` files; warnings fail the build. | no |
| `eslint`, `@eslint/js`, `typescript-eslint`, `globals` | Lint. `globals` names the browser and Node globals so the rules know them. | no |
| `eslint-plugin-svelte` | Svelte-aware lint rules (also bans `{@html}`, which the CSP posture forbids). | no |
| `@playwright/test` | Browser tests on Chromium and WebKit at 1440 and 390 px; fails on any `securitypolicyviolation`. | no |
| `@axe-core/playwright` | Accessibility findings, report only. | no |

## The service worker is ours

The offline shell is a hand-written worker (`sw/sw.template.js`, about 70 lines) that the build (`vite.config.ts`) fills in from the list of files it emitted (`dist/precache.json`, with a hash each). It caches the built shell only, goes to the network first for app pages, and never touches `/api/`, `/events` or `/trial/`. A service-worker library (`vite-plugin-pwa` with `workbox-build`) was tried first and removed: it was about 310 of 490 lockfile packages and every `npm audit` finding, for a worker this small. The lockfile is now about 180 packages and `npm audit` reports 0.

## Not used, on purpose

- SvelteKit: the app is a plain SPA behind Caddy; the router and the build-id check are small and ours.
- UI kits, icon packages, web fonts, charting and editor libraries: none in Stage 1. A heavy library arrives later only on the page that needs it, loaded lazily, with its entry here.
- A service-worker or PWA library: see above.
- A router package, a state library, a fetch wrapper: the browser has `history`, runes and `fetch`.
- utoipa / generated API types: deferred; the types in `src/lib/types.ts` are written by hand until the API is larger.
