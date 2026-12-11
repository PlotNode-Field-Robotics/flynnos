<script lang="ts">
  // The side menu (FT-541), laid out like Home Assistant's: the title and the
  // menu button, the five main places, the More group under them. On a big
  // screen it is docked at the left, open wide or as a narrow icon rail (the
  // menu button switches, the choice is kept on this device). Below 870 px it
  // is a drawer that slides out over the page (a native <dialog>: focus stays
  // inside, Escape and the backdrop close it) and closes when you pick a place.
  // The entries come from the screen files (lib/menu.ts).
  import Icon from './Icon.svelte';
  import { light, lightNow } from './light.svelte';
  import { lightWords } from './lightState';
  import { MENU, currentKey, type MenuEntry } from './menu';
  import { navigateHref, route } from './router.svelte';
  import { shell, toggleMode } from './shell.svelte';

  const main = MENU.filter((e) => e.group === 'main');
  const more = MENU.filter((e) => e.group === 'more');

  // the address's query is read again whenever the screen changes
  const current = $derived(currentKey(route.view, route.view === null ? '' : location.search, shell.picked));
  const rail = $derived(shell.mode === 'rail');

  // Light as status (FT-263): the edge, the words and the badge all follow the
  // same real answer. The edge flashes once when that answer changes, and never
  // otherwise; with reduced motion it never flashes at all.
  const lit = $derived(lightNow());
  const words = $derived(lightWords(lit));

  function go(e: MouseEvent, entry: MenuEntry) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    shell.picked = entry.key;
    // the same screen with another starting query (Tickets, then Codex): draw it again so it reads the address
    if (route.view === entry.screen) shell.visit++;
    navigateHref(entry.href);
    shell.drawer = false;
  }

  let dlg: HTMLDialogElement | undefined = $state();

  $effect(() => {
    if (!dlg) return;
    if (shell.drawer && !dlg.open) dlg.showModal();
    else if (!shell.drawer && dlg.open) dlg.close();
  });

  function backdrop(e: MouseEvent) {
    if (e.target === dlg) shell.drawer = false;
  }
</script>

{#snippet link(entry: MenuEntry, short: boolean)}
  <li>
    <a
      href={entry.href}
      data-menu={entry.key}
      class:active={current === entry.key}
      aria-current={current === entry.key ? 'page' : undefined}
      title={short ? entry.label : undefined}
      onclick={(e) => go(e, entry)}
    >
      <Icon name={entry.icon} />
      <span class:sr={short}>{entry.label}</span>
      {#if entry.key === 'home' && lit.state === 'needs'}
        <span class="badge" data-testid="light-badge">{lit.count}<span class="sr"> need a look</span></span>
      {/if}
    </a>
  </li>
{/snippet}

{#snippet body(drawer: boolean)}
  {@const short = !drawer && rail}
  {#key light.pulse}
    <span class="edge" data-light-edge class:flash={light.pulse > 0} aria-hidden="true"></span>
  {/key}
  <div class="head">
    {#if drawer}
      <button class="icon-btn" type="button" aria-label="Close menu" onclick={() => (shell.drawer = false)}>
        <Icon name="menu" />
      </button>
    {:else}
      <button
        class="icon-btn"
        type="button"
        aria-label={rail ? 'Open the side menu wide' : 'Make the side menu narrow'}
        aria-pressed={!rail}
        onclick={toggleMode}
      >
        <Icon name="menu" />
      </button>
    {/if}
    <span class="brand" class:sr={short}>FlynnOS</span>
  </div>
  <a
    class="status"
    href={MENU.find((e) => e.key === 'home')?.href ?? '/'}
    data-testid="light-status"
    title={short ? words : undefined}
    onclick={(e) => {
      const home = MENU.find((x) => x.key === 'home');
      if (home) go(e, home);
    }}
  >
    <span class="mark" aria-hidden="true"></span>
    <span class:sr={short}>{words}</span>
  </a>
  <ul>
    {#each main as entry (entry.key)}{@render link(entry, short)}{/each}
  </ul>
  {#if more.length > 0}
    <!-- a label, not a heading: the screens own the page's headings -->
    <p class="group" class:short id={drawer ? 'menu-more-drawer' : 'menu-more'}>
      <span class:sr={short}>More</span>
    </p>
    <ul aria-labelledby={drawer ? 'menu-more-drawer' : 'menu-more'}>
      {#each more as entry (entry.key)}{@render link(entry, short)}{/each}
    </ul>
  {/if}
{/snippet}

<nav class="sidebar docked" class:rail data-light={lit.state} aria-label="Main">
  {@render body(false)}
</nav>

<!-- the dialog handles Escape itself; the click is only the backdrop -->
<dialog bind:this={dlg} class="drawer" aria-label="Menu" onclose={() => (shell.drawer = false)} onclick={backdrop}>
  {#if shell.drawer}
    <nav class="sidebar" data-light={lit.state} aria-label="Main">
      {@render body(true)}
    </nav>
  {/if}
</dialog>

<style>
  nav {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: calc(var(--safe-t) + var(--sp-2)) var(--sp-2) calc(var(--safe-b) + var(--sp-3));
    overflow-y: auto;
    background: var(--glass-solid);
  }

  @supports (backdrop-filter: blur(1px)) {
    .docked {
      background: var(--glass-bg);
      backdrop-filter: var(--glass-blur);
    }
  }

  /* docked at the left on a big screen: open wide or a narrow rail */
  .docked {
    position: fixed;
    z-index: 20;
    top: 0;
    bottom: 0;
    left: 0;
    width: var(--side-open);
    border-right: 1px solid var(--line);
  }

  .docked.rail {
    width: var(--side-rail);
    padding-left: var(--sp-1);
    padding-right: var(--sp-1);
  }

  @media (max-width: 869.98px) {
    .docked {
      display: none;
    }
  }

  /* the drawer: below 870 px, over the page from the left */
  dialog {
    position: fixed;
    inset: 0 auto 0 0;
    margin: 0;
    padding: 0;
    width: min(var(--side-open), 85vw);
    max-width: none;
    height: 100%;
    max-height: none;
    border: 0;
    border-right: 1px solid var(--line-strong);
    color: var(--text);
    background: var(--glass-solid);
  }

  dialog[open] {
    display: flex;
    flex-direction: column;
  }

  dialog nav {
    flex: 1;
  }

  dialog::backdrop {
    background: var(--scrim);
  }

  @media (prefers-reduced-motion: no-preference) {
    dialog[open] {
      animation: slide var(--t-med) var(--ease);
    }
  }

  @keyframes slide {
    from {
      transform: translateX(-100%);
    }
  }

  .head {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: var(--top-h);
  }

  .icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 44px;
    height: 44px;
    border: 0;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text-dim);
  }

  .icon-btn:hover {
    color: var(--text);
    background: var(--ink-3);
  }

  .rail .head {
    justify-content: center;
  }

  .brand {
    font-weight: 650;
    font-size: var(--fs-l);
    white-space: nowrap;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  a {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    /* a touch target is 44px on the docked menu too (touchscreen laptops) */
    min-height: 44px;
    padding: 10px var(--sp-3);
    border-radius: var(--radius-s);
    color: var(--text-dim);
    white-space: nowrap;
    transition: color var(--t-fast) var(--ease);
  }

  a:hover {
    color: var(--text);
  }

  a.active {
    color: var(--live);
    background: var(--live-soft);
  }

  .rail a {
    justify-content: center;
    padding: 10px 0;
    position: relative;
  }

  .group {
    margin: var(--sp-3) 0 0;
    padding: 0 var(--sp-3);
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .group.short {
    margin: var(--sp-2) var(--sp-2) 0;
    padding: 0;
    border-top: 1px solid var(--line);
  }

  /* the light: a thin edge in the state's colour, the words beside it carry
     the same meaning (colour is never the only signal) */
  nav {
    --edge: var(--line-strong);
  }

  nav[data-light='ok'] {
    --edge: var(--up);
  }

  nav[data-light='needs'] {
    --edge: var(--needs);
  }

  nav[data-light='stale'] {
    --edge: var(--text-faint);
  }

  .edge {
    position: absolute;
    left: 0;
    top: var(--sp-4);
    bottom: var(--sp-4);
    width: 3px;
    border-radius: 0 3px 3px 0;
    background: var(--edge);
  }

  nav[data-light='needs'] .edge {
    box-shadow: 0 0 14px var(--needs-soft);
  }

  nav[data-light='stale'] .edge {
    background: repeating-linear-gradient(var(--text-faint) 0 6px, transparent 6px 10px);
  }

  /* one soft flash when the real answer changed: decoration only, and only
     for people who have not asked for less motion */
  @media (prefers-reduced-motion: no-preference) {
    .edge.flash {
      animation: edge-flash 1.4s var(--ease) 1;
    }
  }

  @keyframes edge-flash {
    0% {
      filter: brightness(1.8);
      box-shadow: 0 0 26px var(--edge);
    }
    100% {
      filter: none;
    }
  }

  .status {
    gap: var(--sp-2);
    font-size: var(--fs-s);
    color: var(--text);
  }

  .rail .status {
    justify-content: center;
  }

  .mark {
    flex: none;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    border: 2px solid var(--text-faint);
  }

  nav[data-light='ok'] .mark {
    background: var(--up);
    border-color: var(--up);
  }

  nav[data-light='needs'] .mark {
    background: var(--needs);
    border-color: var(--needs);
  }

  nav[data-light='stale'] .mark {
    border-style: dashed;
    border-color: var(--text-dim);
  }

  .badge {
    min-width: 20px;
    margin-left: auto;
    padding: 0 6px;
    border-radius: 10px;
    background: var(--needs);
    color: var(--ink);
    font-size: 12px;
    font-weight: 700;
    text-align: center;
  }

  .rail .badge {
    position: absolute;
    top: 2px;
    right: 2px;
    min-width: 16px;
    padding: 0 4px;
    font-size: 10px;
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
