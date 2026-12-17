<script lang="ts">
  // All screens (FT-541 audit, was More): every place in FlynnOS on one list,
  // built from the screen files (web/src/screens, the router's SCREENS), so a
  // new screen shows up here by its file. Then This build and Install. No
  // settings live here: they are on Settings, and appearance on Profile. The
  // old /index page sends here.
  import { findAction } from '../lib/actions.svelte';
  import { MENU } from '../lib/menu';
  import { SCREENS, navigateHref, navigate } from '../lib/router.svelte';

  interface Row {
    key: string;
    label: string;
    hint: string;
    href: string;
    /** The screen it opens. */
    screen: string;
    /** The menu entry it stands for, when it opens a screen preset by a starting query (Tickets, Codex). */
    menu: string | null;
  }

  // One row per screen, in the screen files' order. A screen reached only
  // preset by a starting query (Views: Tickets and Codex) is listed by those
  // entries, never as the generic screen (FT-541 audit). This page is not a row.
  const rows: Row[] = SCREENS.flatMap((s): Row[] => {
    if (s.id === 'more') return [];
    const own = MENU.filter((e) => e.screen === s.id);
    if (own.length > 0 && own.every((e) => e.query.length > 0)) {
      return own.map((e) => ({
        key: e.key,
        label: e.label,
        hint: `${e.label} as a list, a table or a board`,
        href: e.href,
        screen: s.id,
        menu: e.key,
      }));
    }
    return [{ key: s.id, label: s.label, hint: s.hint, href: s.href, screen: s.id, menu: null }];
  });

  function open(r: Row) {
    if (r.menu) navigateHref(r.href, r.menu);
    else navigate(r.screen);
  }

  /** A row is the touch control of a shortcut that names this page as its way in (`via: 'more'`). */
  function actionOf(id: string): string | undefined {
    const a = findAction(`nav.${id}`);
    return a?.via === 'more' ? a.id : undefined;
  }
</script>

<div class="page">
  <h1>All screens</h1>
  <ul class="list" aria-label="Screens">
    {#each rows as r (r.key)}
      <!-- named by the label alone: the hint is a description -->
      <li>
        <button
          type="button"
          data-screen={r.key}
          data-action={r.menu ? undefined : actionOf(r.screen)}
          aria-labelledby={`all-${r.key}`}
          aria-describedby={`all-${r.key}-hint`}
          onclick={() => open(r)}
        >
          <span id={`all-${r.key}`}>{r.label}</span>
          <span class="hint" id={`all-${r.key}-hint`}>{r.hint}</span>
        </button>
      </li>
    {/each}
  </ul>
  <ul class="list" aria-label="This device">
    <li>
      <button type="button" onclick={() => navigate('more', 'build')}>
        <span>This build</span>
        <span class="hint">Version, server and update state</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('more', 'install')}>
        <span>Install on a device</span>
        <span class="hint">Add FlynnOS to a home screen</span>
      </button>
    </li>
  </ul>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    max-width: 60ch;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    overflow: hidden;
  }

  li + li {
    border-top: 1px solid var(--line);
  }

  .list button {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    width: 100%;
    min-height: 56px;
    padding: var(--sp-3) var(--sp-4);
    background: transparent;
    border: 0;
    color: var(--text);
    text-align: left;
  }

  .list button:hover {
    background: var(--ink-3);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
