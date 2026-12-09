# web: the FlynnOS Portal app

A Svelte 5 single-page app (runes, TypeScript, plain Vite, no SvelteKit). It is built on GitHub only, ships in the same signed release as the daemon, and is served as static files by Caddy (`deploy/caddy/`). Nothing personal shows in it yet: sign-in is the next stage, so every page says honestly why it is empty.

## Why Svelte (R4, F-066)

Rust stays the authority for data, rules, search and file parsing. The browser uses Svelte because it is the lightest way to a polished interface that runs well on low-powered devices (F-066).

## Layout

- `src/styles/tokens.css`: the whole look as design tokens (ink `#0E1014`, cyan live, amber needs you, green up, red down; system font stack, 13.5 to 17 px). Components use these names only.
- `src/lib/`: the shell (floating glass sidebar on a desktop, bottom bar on a phone, detail as a sheet), the router (view and sheet live in the URL), the build-id "update ready" check, the `/events` client and the hand-written API types (`types.ts`, matching `crates/flynnos-portal-api`).
- `src/views/`: Home, Search, Capture, Assets, More. No fake data or motion: empty states say why they are empty (RL-16).
- `sw/sw.template.js`: the hand-written service worker; the build fills in its file list (`dist/sw.js`, `dist/precache.json`). It caches the app shell only and never touches `/api/`, `/events` or `/trial/`.
- `scripts/`: precompression (brotli and gzip with Node's own zlib), size report, privacy gate over `dist/`, OSV report, and `serve-dist.mjs`, the local static server the tests use (it sends Caddy's exact security headers, read from `deploy/caddy/Caddyfile.template`).
- `e2e/`: Playwright on Chromium and WebKit at 1440 and 390 px. A CSP violation fails the run; axe and screenshots are report-only.

## Rules the page lives under

The CSP in `deploy/caddy/Caddyfile.template` allows scripts, styles, images, workers and requests from this origin only. So: no inline `<script>`, no `style="..."` attributes (use classes; setting `element.style` from code is fine), no remote fonts, icons or scripts, no `{@html}`. `backdrop-filter` is used on three fixed surfaces only (sidebar, bottom bar, sheet), with a solid fallback. `prefers-reduced-motion` stops all decorative animation.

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

`npm run dev` starts Vite for local work; API calls then get Vite's 404, which the app shows as "not reachable".

## Dependencies

Every package and why is in [`DEPENDENCIES.md`](DEPENDENCIES.md). A new package needs a reason there, and a reviewer checks the list.

## Deferred

- OpenAPI from Rust (utoipa) and generated TypeScript types: the API has a handful of routes, so the types are written by hand until it grows.
- The sign-in screen's button does nothing yet but say so; "Open the empty shell" on that screen goes away with Stage 2.
