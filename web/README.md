# web: the FlynnOS Portal app

A Svelte 5 single-page app (runes, TypeScript, plain Vite, no SvelteKit). It is built on GitHub only, ships in the same signed release as the daemon, and is served as static files by Caddy (`deploy/caddy/`). Every screen except sign-in and enrol needs a session; a signed-out visit, or a 401 from the server, goes to sign-in. The data screens read the server's routes; Assets has no screen of its own yet and links to the generic list (`/views?kind=asset`).

## Why Svelte (R4, F-066)

Rust stays the authority for data, rules, search and file parsing. The browser uses Svelte because it is the lightest way to a polished interface that runs well on low-powered devices (F-066).

## Layout

- `src/styles/tokens.css`: the whole look as design tokens (ink `#0E1014`, cyan live, amber needs you, green up, red down; system font stack, 13.5 to 17 px). Components use these names only.
- `src/lib/`: the shell (FT-541, laid out like Home Assistant: a side menu docked at the left from 870 px, open wide or a 56 px icon rail, and a drawer below that; a 56 px top bar on every screen; detail as a sheet; the menu entries come from the `menu` field of each screen file, `lib/menu.ts`), the router (view and sheet live in the URL), the build-id "update ready" check, the `/events` client and the hand-written API types (`types.ts`, matching `crates/flynnos-portal-api`).
- `src/views/`: SignIn (`/signin`, passkey, discoverable), Enrol (`/enrol`, reads the link from the `#` part, clears it, sends it only in the enrol call bodies), Security (`/security`: passkeys, sessions, agent tokens, revoke with a fresh Face ID check, sign out, sign out everywhere), and one file per other screen (`src/screens/` names them). No fake data or motion: empty states say why they are empty (RL-16).
- `src/views/Approve.svelte` (`/approve/<id>`, Portal stage 11): the physical OK page. It shows an agent-proposed power change as the plan's own operations (from the server's stored record), the agent's summary and safety case beside them, and approves or denies with a fresh Face ID check over that decision's challenge (`src/lib/approvals.ts`). Only the session bound with `sudo flynnosd owner approval-device` (the iPhone) can open it. It runs under its own page rules (`(approve_csp)` in the Caddyfile: no worker) and the service worker never answers for it. `src/lib/needs.svelte.ts` drives the "1 thing needs you" link on every screen.
- `src/lib/actions.svelte.ts`, `Toolbar.svelte`, `Palette.svelte`, `globalActions.ts`: the touch-first pattern. An action declares its shortcut and its visible touch control in one place; `e2e/touch.phone.spec.ts` enumerates them at a phone viewport. Read [`STYLE.md`](STYLE.md) ("Touch first") before adding a screen.
- `src/lib/auth.ts`, `webauthn.ts`: the `/api/v1/auth` calls and the passkey calls, written by hand (no library).
- `sw/sw.template.js`: the hand-written service worker; the build fills in its file list (`dist/sw.js`, `dist/precache.json`). It caches the app shell only and never touches `/api/`, `/events`, `/trial/` or `/approve/`.
- `scripts/`: precompression (brotli and gzip with Node's own zlib), size report, privacy gate over `dist/`, OSV report, and `serve-dist.mjs`, the local static server the tests use (it sends Caddy's exact security headers, read from `deploy/caddy/Caddyfile.template`).
- `e2e/`: Playwright on Chromium and WebKit at 1440 and 390 px. A CSP violation fails the run; axe and screenshots are report-only. The auth API is mocked (`mockapi.ts`, synthetic data); passkey steps use Chromium's virtual authenticator (`*.chromium.spec.ts`), WebKit runs the rest. A file name says where it runs: `*.phone.spec.ts` at 390 px, `*.desktop.spec.ts` at 1440 px.

## Rules the page lives under

The CSP in `deploy/caddy/Caddyfile.template` allows scripts, styles, images, workers and requests from this origin only. So: no inline `<script>`, no `style="..."` attributes (use classes; setting `element.style` from code is fine), no remote fonts, icons or scripts, no `{@html}`. `backdrop-filter` is used on three fixed surfaces only (side menu, top bar, sheet), with a solid fallback. `prefers-reduced-motion` stops all decorative animation.

## Commands

```sh
npm ci --ignore-scripts   # always from the lockfile, never running install scripts
npm run check             # svelte-check, warnings fail
npm run lint              # ESLint (eslint-plugin-svelte, typescript-eslint)
npm run build             # dist/ plus .br and .gz files
npm run size              # bundle size table
npm run privacy           # privacy gate over dist/
npm run e2e               # Playwright (needs `npx playwright install chromium webkit`); CI runs this
```

`npm run dev` starts Vite for local work; API calls then get Vite's 404, which the app shows as "cannot reach the server". Passkeys need a real site name over https (or `localhost`), so test sign-in against the deployed Portal.

## Dependencies

Every package and why is in [`DEPENDENCIES.md`](DEPENDENCIES.md). A new package needs a reason there, and a reviewer checks the list.

## Deferred

- OpenAPI from Rust (utoipa) and generated TypeScript types: the API has a handful of routes, so the types are written by hand until it grows.
- The trial's note editor (`trials/svelte-iphone`, removed from the repository; its last version is at commit 918d01b1e3d5) is not ported; when it is, its undo, redo and format controls follow the touch rule.
- The session check uses `GET /api/v1/auth/security` (200 or 401) because the server has no `/me` route.
