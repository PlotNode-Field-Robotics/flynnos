# Svelte style guide for agents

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
- Targets are at least 44 by 44 CSS px. Inputs are at least 16px font so iOS
  does not zoom.
- Dialogs, menus, tabs and comboboxes come from Bits UI. Do not hand-roll them.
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

## Size and speed

- Every view and every heavy library is a dynamic `import()` chunk. Only the
  shell and the first screen load first.
- Long lists are virtualised (`src/lib/VirtualList.svelte`).
- New dependency: add its reason to the README dependency budget in the same
  change, pin the exact version, and keep `package-lock.json` committed.
- Install with `npm ci --ignore-scripts`. No package may need an install script.

## Before you push

`npm run check`, `npm run lint`, `npm run build`. Tests run on GitHub, not
locally.
