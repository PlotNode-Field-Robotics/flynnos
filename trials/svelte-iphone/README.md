# Svelte iPhone trial (Portal stage 0)

A throwaway single-page app that answers one question before any Portal feature
is built: can Svelte 5 on plain Vite reach iPhone quality, and run well on
low-powered devices, under the strict Content-Security-Policy, using code we own
for the known gaps? (Sea FT-236, decision F-066.) If a piece fails, the fallback
is React 19 + Vite. All data is synthetic. Nothing here ships to users.

## What it tests

| View | Piece | How it is built |
|---|---|---|
| Sheet | Bottom sheet with drag-to-dismiss | Bits UI Dialog (focus trap, Escape, scroll lock) plus our own pointer-event drag on the handle; Close button as the non-gesture way out |
| Board | Accessible drag-and-drop columns | Our own: pointer events from a grip (touch and mouse), keyboard model (Space grabs, arrows move, Space drops, Escape cancels), live-region announcements |
| Tickets | 5,000 virtualised rows, command palette | Our `VirtualList` (fixed row height, absolute rows, table ARIA with row counts); filter and selection in the URL; palette is Bits UI Dialog plus our own listbox (see findings) |
| Parts | Dialog, menu, tabs, combobox, focus | Bits UI; focus return after the dialog closes is checked |
| Docs | PDF.js page view, CodeMirror note | Both lazy-loaded chunks, fetched on button press; a generated synthetic 2-page PDF |
| (all) | Router with view state in the URL | Our `router.svelte.ts` on the History API; reload, Back and shared links restore the screen |
| (all) | Installs to the Home Screen | Web manifest, standalone display, generated geometric icons |

## Rules the project enforces

- Runes mode for the whole project (`compilerOptions.runes`).
- `svelte-check --fail-on-warnings`, TypeScript pinned at 6.0.3 (svelte-check
  crashed on 7.0.2 in earlier research).
- `eslint-plugin-svelte` recommended config.
- `npm ci --ignore-scripts` from a committed `package-lock.json`.
- The agent style guide is [`STYLE.md`](STYLE.md).

## Run it

```sh
cd trials/svelte-iphone
npm ci --ignore-scripts
npm run check      # svelte-check, warnings fail
npm run lint
npm run build      # writes dist/
npm run sizes      # first-load gzip and brotli sizes (Markdown)
npm run preview    # serves dist/ at http://127.0.0.1:4173/trial/ WITH the real CSP header
npm run smoke      # Playwright tour (needs: npx playwright install chromium webkit)
npm run assets     # regenerate the icons and the sample PDF (output is committed)
```

CI (`.github/workflows/svelte-trial.yml`) runs all of that on pull requests that
touch this folder, uploads `dist/` as the artifact `svelte-trial-dist`, and puts
the sizes and the throttled timings in the job summary. Nothing is deployed from
CI.

The app is built for the path `/trial/` (Vite `base`), because it is served on
the same origin as the future Portal. `npm run preview` serves it the same way.

## The CSP

```
default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self';
img-src 'self' data: blob:; worker-src 'self' blob:; manifest-src 'self';
base-uri 'none'; form-action 'none'; frame-ancestors 'none'
```

One source of truth: `csp.mjs`. It is sent as a header by `scripts/serve.mjs`
(local preview and the Playwright tour), and emitted as a `<meta http-equiv>`
tag first in `<head>` of the built `index.html` for hosts that cannot set
headers (the meta version omits `frame-ancestors`, which browsers ignore in a
meta tag). In production the header comes from the web server, for example Caddy:

```caddyfile
# dist/ of the svelte-trial-dist artifact lives in /srv/trial/ (any directory works)
handle_path /trial/* {
	root * /srv/trial
	header {
		Content-Security-Policy "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data: blob:; worker-src 'self' blob:; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
		X-Content-Type-Options nosniff
		Referrer-Policy no-referrer
	}
	try_files {path} /index.html
	file_server
}
redir /trial /trial/
```

Caddy's `file_server` already sends the right MIME types (`.mjs` and `.js` as
`text/javascript`, `.webmanifest` as `application/manifest+json`); keep
`X-Content-Type-Options nosniff` on, so a wrong type is an error, not a guess.

Differences from the plain baseline, each with its reason:

- `manifest-src 'self'` was added. `default-src 'none'` also blocks the web app
  manifest fetch, and without a manifest there is no standalone install. This
  is not a loosening of scripts or styles.
- `img-src` includes `data: blob:` and `worker-src` includes `blob:` as the
  baseline in the brief says. PDF.js uses a same-origin module worker, so `blob:`
  for workers is not exercised by this build.
- Not added: `unsafe-inline`, `unsafe-eval`, `wasm-unsafe-eval`, `font-src`.
  PDF.js is started with `useWasm: false` (no WebAssembly compile) and
  `disableFontFace: true` (glyphs are drawn as paths; with font faces on, even
  the bundled standard fonts were blocked by `font-src`, found by running it).

MIME types the host must serve: `.mjs` as `text/javascript` (the PDF.js worker is
`assets/pdf.worker.min-*.mjs`; a wrong type stops the worker), `.js` as
`text/javascript`, `.css` as `text/css`, `.webmanifest` as
`application/manifest+json`, `.png` `image/png`, `.pdf` `application/pdf`,
`.ttf` `font/ttf`. No `.wasm` is served. Redirect `/trial` to `/trial/`.

## Findings so far (from building and a local Chromium check)

- **Bits UI Command breaks the CSP.** It renders `<div style="display: contents">`
  from a template; the HTML parse of an inline `style` attribute is blocked by
  `style-src 'self'`. The palette uses Bits UI Dialog and our own listbox. The
  other Bits UI parts used here (Dialog, DropdownMenu, Tabs, Combobox) raised
  no violation.
- **CodeMirror injects a `<style>` element** when it lives in the document, which
  is blocked. In a shadow root it uses a constructed stylesheet, which is
  allowed. The note editor mounts in a shadow root.
- **PDF.js** needs `disableFontFace: true` and `useWasm: false` under this CSP
  (above). A PDF with JPEG2000 or JBIG2 images would want WebAssembly; that
  would need `'wasm-unsafe-eval'` and is a decision for when real documents
  matter.
- Svelte `style:prop` directives and `el.style.x` are CSSOM and are allowed;
  only string `style="..."` in markup is a problem (STYLE.md says so).

## Dependency budget

Runtime (all exact-pinned; every one is in the app):

| Package | Why |
|---|---|
| `svelte` 5.60.2 | The framework (F-066). Compiles away; the runtime is the first-load bulk |
| `bits-ui` 2.24.0 | Accessible dialog, menu, tabs, combobox: the brief says use it rather than hand-roll ARIA. Lazy chunks |
| `pdfjs-dist` 6.5.438 | PDF page view. Lazy chunk plus a same-origin worker |
| `@codemirror/state`, `@codemirror/view`, `@codemirror/commands` | The note editor, the smallest useful set (no basic-setup, no language packs). Lazy chunk |

Dev only:

| Package | Why |
|---|---|
| `vite` 8.4.2, `@sveltejs/vite-plugin-svelte` 7.3.3 | Build (plain Vite, no SvelteKit: its inline bootstrap script breaks the strict CSP) |
| `typescript` 6.0.3 | Pinned: a version svelte-check works with |
| `svelte-check` 4.7.9 | Type and a11y check, warnings fail |
| `eslint` 10.16.0, `@eslint/js`, `typescript-eslint` 8.75.0, `eslint-plugin-svelte` 3.24.1, `globals` | Lint, recommended config |
| `@playwright/test` 1.65.2 | The CSP-violation smoke tour in Chromium and WebKit |
| `@types/node` 22.20.7 | Types for the config and test files |

Not used on purpose: any router library, any drag-and-drop library, any virtual
list library, any state library, any CSS framework.

## Measured sizes

From `npm run sizes` on this build (the CI summary repeats it on every run):

| | raw KB | gzip KB | brotli KB |
|---|---:|---:|---:|
| First-load JavaScript (1 file, includes the Home view) | 63.7 | 24.5 | 22.2 |
| First-load CSS | 2.9 | 1.1 | 0.9 |
| Lazy: PDF viewer chunk | 434.7 | 129.2 | 107.7 |
| Lazy: PDF.js worker | 1242.1 | 369.5 | 303.6 |
| Lazy: note editor chunk | 269.9 | 86.5 | 75.3 |
| Lazy: Parts view (Bits UI) | 103.9 | 28.5 | 24.5 |
| Lazy: shared dialog chunk | 48.5 | 15.5 | 14.0 |

Time to first screen on the iPhone is shown on the Home view ("First screen") and
must be read there. The 4x-throttled Chromium timings are in the CI job summary.

## Manual test list for Flynn

Open the CI artifact build at the trial address on each device. The Home view
shows "CSP violations": it must say 0 at the end of every check.

### iPhone 15 Pro, installed from Safari (Share, then Add to Home Screen)

Open the trial page in Safari, add it to the Home Screen, then do everything
below from the new icon. The Home page has a "CSP violations" line: it must read 0
at the end.

1. Tap the icon. Pass: it fills the whole screen with no Safari bars, and "First screen" says under about a second.
2. Sheet: tap Open sheet, drag the grey bar down a little and let go. Pass: the sheet follows your finger and springs back.
3. Sheet: open it again and flick the bar down fast. Pass: it closes; swiping Back afterwards does not bring it back.
4. Board: touch the dotted grip on a card and drag it to another column. Pass: the card follows your finger, a blue line shows where it will land, and it lands there.
5. Board: put a finger on the empty part of a card and scroll the page. Pass: the page scrolls and no card moves.
6. Tickets: flick through the long list as fast as you can. Pass: no white gaps and no stutter.
7. Tickets: tap Search. Pass: the keyboard comes up by itself with the cursor in the box (if it does not, tell me: that is the iOS rule about focus I tried to work around).
8. Tickets: type T-0500 and press Go or Enter. Pass: the list jumps to that ticket and marks it; swiping Back does not reopen Search.
9. Parts: open the dialog, the menu, the tabs and the combobox, and pick a place. Pass: each opens and closes, and the chosen place stays in the box.
10. Docs: tap Load PDF viewer, then Next and Previous quickly a few times. Pass: a crisp page shows every time, no blank page, no error text.
11. Docs: tap Load note editor and type. Pass: the keyboard works, text appears, undo works.
12. Pull down the page or rotate the phone, then reload while on Tickets. Pass: you land on the same screen with the same filter.

### Pixel Slate, Chrome (Fedora/GNOME)

Same steps with the mouse and keyboard. Use the trial page in a normal Chrome tab,
and if Chrome offers Install, install it and use that window too.

1. Open the page. Pass: first screen appears quickly and "CSP violations" says 0.
2. Sheet: drag the grey bar down with the mouse. Pass: it follows the mouse and closes, and Back does not reopen it.
3. Board: with Tab go to a card, press Space, arrow keys to move it, Space to drop. Pass: it moves, a ring is always visible, and Escape puts it back.
4. Board: drag by the grip with the mouse or the touchscreen. Pass: the same as on the iPhone.
5. Tickets: scroll the long list with the wheel, the touchscreen and Page Down. Pass: smooth, with no blank areas.
6. Press Ctrl+K and type a ticket number such as T-1200, then Enter. Pass: the list jumps there; Up and Down arrows then walk row by row.
7. Parts and Docs: same as iPhone steps 9 to 11. Pass: the same.

### Raspberry Pi browser

1. Tickets: scroll the list. Pass: usable (a bit slower than the others is fine, frozen is not).
2. Tickets: open Search and type slowly. Pass: letters appear without long pauses.
3. Sheet: open and close it. Pass: it opens and closes.
4. Docs: Load PDF viewer. Pass: the page appears. Note anything that feels slow.

### What counts as a fail

Any piece that cannot be made smooth on the iPhone with code we own, any CSP
violation count above 0, or an unusable Pi. Per F-066, a fail means switching to
React 19 + Vite before other front-end work.
