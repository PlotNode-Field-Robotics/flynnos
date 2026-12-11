# Portal style guide for agents

This is the guide for `web/` (the Portal app). It started as the guide of the
iPhone trial (`trials/svelte-iphone/STYLE.md`, F-071 passed it; the trial was
removed after commit 918d01b1e3d5) and now lives here, with the touch rule below added.

Every agent brief that touches front-end code loads this file. It is short on
purpose. The compiler and `svelte-check --fail-on-warnings` enforce most of it;
the rest is review.

## Project setup (do not change without a decision)

- Svelte 5, plain Vite single-page app. No SvelteKit.
- `compilerOptions.runes: true` for the whole project. Legacy syntax is a build
  error, so do not "fix" it by turning runes off.
- TypeScript is pinned (svelte-check crashed on one release). Do not bump it
  inside a feature change.
- The CSP has no `unsafe-inline`. See "CSP" below before adding any styling or
  library.

## Runes only

- State: `let x = $state(0)`. Big read-only data: `$state.raw`.
- Computed values: `$derived(expr)` or `$derived.by(() => ...)`. Never an
  `$effect` that assigns to state to compute something.
- `$effect` is only for talking to things outside Svelte: the DOM, timers,
  subscriptions, scrolling, network. Always return the cleanup.
- Props: `let { a, b = 1, children }: Props = $props();` with a `Props` type.
  Two-way props use `$bindable()` and are rare.
- No `export let`, no `$:`, no `$$props`, no `$$restProps`.

## Events, slots, stores

- Events are plain attributes: `onclick={...}`, `oninput={...}`. Never
  `on:click`. Components take callback props (`onclose`), never
  `createEventDispatcher`.
- Content comes in as snippets: `{#snippet row(item)}...{/snippet}` and
  `{@render children()}`. Never `<slot>`.
- No stores. No `writable`, `readable`, `derived`, `$store` auto-subscription.
  Shared state is a class or object with `$state` fields in a `.svelte.ts` file
  (see `src/lib/router.svelte.ts`).
- Lists are keyed: `{#each items as item (item.id)}`.

## Structured data

- `$state` values are proxies. Call `$state.snapshot(value)` before handing them
  to `structuredClone`, IndexedDB, `postMessage` or `JSON` consumers that care.
- Never mutate props. Copy, or ask the parent through a callback.

## Accessibility

- Use real elements: `button`, `a`, `input`, `ul`. A clickable `div` is a bug.
- Anything draggable also works from the keyboard and says what happened in a
  live region (see `src/views/Board.svelte`).
- Every gesture has a button alternative (the sheet has a Close button).
- Every keyboard shortcut has a visible touch control: see "Touch first".
- Targets are at least 44 by 44 CSS px. Inputs are at least 16px font so iOS
  does not zoom.
- Dialogs are the native `<dialog>` (see `src/lib/Sheet.svelte` and
  `src/lib/Palette.svelte`): focus stays inside, Escape closes, the page behind
  is inert. Do not hand-roll a modal. A new component library needs a reason in
  `DEPENDENCIES.md`.
- Never silence a Svelte a11y warning without a comment saying why.

## CSP (`script-src 'self'; style-src 'self'; ...`)

- No `<style>` created at runtime, no static `style="..."` in markup, no
  `eval`, no `new Function`, no inline scripts, no CDN.
- Dynamic styles go through CSSOM: the `style:prop={value}` directive or
  `el.style.x = ...`. Both are allowed. A string `style="..."` in a template is
  parsed from HTML and blocked.
- Libraries that inject `<style>` (CodeMirror) go in a shadow root so they use
  constructed stylesheets. Check any new library: build, open it in Chromium,
  look for `securitypolicyviolation`. The Playwright tour fails on one.

## Touch first (FT-455, F-071)

The Portal is used mostly on an iPhone. A keyboard shortcut is a desktop extra,
never the only way to do something.

- **The rule.** Every action reachable by a keyboard shortcut also has a visible
  touch control on a phone. No hotkey-only actions. Do not use a hotkey as the
  design; use buttons (or a long-press that also has a button).
- **Declare it once.** An action is declared in one place, with its shortcut and
  where its touch control is: `registerAction({ id, label, shortcut?, touch, run })`
  from `src/lib/actions.svelte.ts`. `touch` is required, so a shortcut cannot be
  added without saying where the control is:
  - `touch: 'button'`: a visible button marked `data-action="<id>"`. Put it on
    the screen with `<Toolbar ids={[...]} label="..." />` (the shared row of
    action buttons), or on a nav link. Screen-level actions are registered when
    the screen mounts (`onMount`, return the cleanup) so they exist only while
    shown.
  - `touch: 'menu'`: an entry of the side menu (the drawer on a phone) marked
    `data-action="<id>"`; with `via: '<menu key>'`, a button marked
    `data-action="<id>"` on the screen that entry opens (All screens > Security).
  - `touch: 'palette'`: for rare, screen-wide actions, listed by the palette's
    **Commands** button. That button is hidden for now (FT-541 audit), so the
    touch check fails anything declared this way until it is back.
  - `touch: 'extra'`: a desktop extra that only gathers actions which each have
    their own touch control: the palette itself while its button is hidden.
  - Global actions live in `src/lib/globalActions.ts`.
- **The palette.** `mod+k` opens it on a desktop. Its Commands button is
  hidden for now (FT-541 audit; `SHOW_COMMANDS` in `src/lib/TopBar.svelte`),
  so nothing may live only in the palette: everything it lists has its own
  control (a button, the top bar's Search, or a menu entry).
- **Targets.** Every control is at least 44 by 44 CSS px, has a visible text or
  an `aria-label`, and is not covered by the bottom bar or a sheet. Shortcut
  hints (`<kbd class="kbd">`) are hidden on devices with no hover, so a phone
  never reads "press g then h".
- **The check.** `e2e/touch.phone.spec.ts` runs at 390 px on Chromium and WebKit.
  It reads the declared list from the page (`window.__flynnActions`) and, for
  every action on every screen, fails when its control is not on screen, is too
  small, has no name, is covered, or (for `palette`) is not listed. When you add
  a screen, add its route to `ROUTES` in that file.
- **What blocks.** The UI gate blocks only a crash, a refusal by ARCADE caused by
  what the UI sent, or a CSP violation (RL-44). The touch check is a review rule
  and a normal e2e test, so a missing control fails the PR's own tests.
- **Editor screens (future).** Undo, redo and formatting are buttons in the
  screen's toolbar, as actions with a shortcut and `touch: 'button'`. The trial's
  note editor is not ported yet; when it is, it follows this section.

## Where things live (FT-541 audit)

- **Settings.** Every setting is on Settings (`/settings`), except Profile's
  own: appearance (theme, text size, motion) and how the side menu sits. No
  other screen holds a setting; a new one goes on Settings.
- **All screens.** `/more` is the one list of every screen, built from the
  screen files, then This build and Install. It holds no settings. A screen
  reached only preset by a starting query (Views) is listed, and in the menu,
  by its presets (Tickets, Codex), never as the generic screen.
- **Notifications.** Anything waiting on Flynn (approvals included) is a row
  in the bell's list and counts in its bubble; no banner or dot elsewhere.

## Themes and text size (FT-55)

- Colours are tokens only: `src/styles/themes.css` has one block per theme
  (`:root[data-theme='...']`), all defining the same names. Components use
  `var(--...)`; no hex or `rgb()` in a component. Add a colour by adding the
  token to every block.
- Sizes are rem (`tokens.css`), so the text-size setting (root font-size on
  `<html>`, `data-size`) scales type, space and layout together. Use `rem` for
  type and spacing; `px` only for hairlines, radii and the 44 px touch minimum.
- The choice (theme, size, motion, made on Profile) is per device in `localStorage`
  (`flynnos.appearance`), applied before first paint by `public/theme-init.js`:
  a classic script file, never inline (the CSP has no `unsafe-inline`, no
  hashes). A first visit is always Field Kit; `prefers-reduced-motion` is read
  once, as the first-visit default for the motion setting, then saved.
- `npm run contrast` (a CI step) computes WCAG contrast for every theme's text
  and UI pairs (4.5:1 text, 3:1 large text and UI) and checks that
  `themes.css`, `theme-init.js` and `lib/appearance.svelte.ts` list the same
  themes. A new theme or colour that fails does not merge.

## Size and speed

- Every view and every heavy library is a dynamic `import()` chunk. Only the
  shell and the first screen load first.
- Long lists are virtualised (the trial's `VirtualList.svelte` is the model).
- New dependency: add its reason to `DEPENDENCIES.md` in the same
  change, pin the exact version, and keep `package-lock.json` committed.
- Install with `npm ci --ignore-scripts`. No package may need an install script.

## Before you push

`npm run check`, `npm run lint`, `npm run build`. Tests run on GitHub, not
locally.
