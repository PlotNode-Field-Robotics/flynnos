<script lang="ts">
  // The side menu (FT-541), laid out like Home Assistant's: the title and the
  // menu button, the five main places, the More group under them, then at the
  // bottom Settings, the notifications bell and the signed-in person. On a big
  // screen it is docked at the left, open wide or as a narrow icon rail (the
  // menu button switches; Profile picks docked, auto or hidden). Below 870 px,
  // or always when hidden, it is a drawer that slides out over the page (a
  // native <dialog>: focus stays inside, Escape and the backdrop close it) and
  // closes when you pick a place. The entries come from the screen files
  // (lib/menu.ts).
  //
  // Edit mode (the lock button, or hold the title): a drag handle per entry
  // (pointer drag, or the arrow keys on the handle), an eye to hide it, Reset
  // and Done. The order and the hidden entries are kept on this device
  // (shell.svelte.ts says why).
  import { tick } from 'svelte';
  import { findAction } from './actions.svelte';
  import { approvalHref } from './approvals';
  import Icon from './Icon.svelte';
  import { light, lightNow } from './light.svelte';
  import { lightWords } from './lightState';
  import { MENU, litKey, type MenuEntry } from './menu';
  import { needs } from './needs.svelte';
  import { hrefFor, linkClick, navigateHref, route } from './router.svelte';
  import { isRail, moveEntry, ordered, resetMenu, setHidden, shell, toggleMode } from './shell.svelte';

  const foot = MENU.filter((e) => e.group === 'foot');

  // follows the address and the entry picked for this history step (Back and Forward too)
  const current = $derived(litKey());
  const rail = $derived(isRail());
  const editing = $derived(shell.editing);
  const main = $derived(ordered('main').filter((e) => editing || !shell.hidden.includes(e.key)));
  const more = $derived(ordered('more').filter((e) => editing || !shell.hidden.includes(e.key)));

  // Light as status (FT-263): the edge, the words and the badge all follow the
  // same real answer. The edge flashes once when that answer changes, and never
  // otherwise; with reduced motion it never flashes at all.
  const lit = $derived(lightNow());
  const words = $derived(lightWords(lit));

  /** What edit mode last did, for screen readers. */
  let said = $state('');
  /** The bell's panel. */
  let bellOpen = $state(false);

  function go(e: MouseEvent, entry: MenuEntry) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    // the same entry again: draw the screen afresh (another entry on the same screen redraws by itself, App.svelte)
    if (route.view === entry.screen && current === entry.key) shell.visit++;
    navigateHref(entry.href, entry.key);
    shell.drawer = false;
  }

  function goProfile(e: MouseEvent) {
    linkClick(e, 'profile');
    if (e.defaultPrevented) shell.drawer = false;
  }

  let dlg: HTMLDialogElement | undefined = $state();
  let docked: HTMLElement | undefined = $state();

  // The open menu is as wide as its longest entry (CSS max-content, between a
  // floor and a ceiling): the page beside it follows that measured width
  // (--side-open on the root, read by App.svelte and the bell's panel).
  // Hiding or renaming an entry changes it by itself; the rail stays 56 px.
  $effect(() => {
    const nav = docked;
    if (!nav) return;
    const root = document.documentElement;
    const ro = new ResizeObserver(() => {
      if (nav.classList.contains('rail')) return;
      const w = nav.getBoundingClientRect().width;
      if (w > 0) root.style.setProperty('--side-open', `${Math.ceil(w)}px`);
    });
    ro.observe(nav);
    return () => ro.disconnect();
  });

  /** The action a menu entry stands for (its shortcut's touch control), if any. */
  function actionOf(entry: MenuEntry): string | undefined {
    const id = `nav.${entry.key}`;
    return findAction(id) ? id : undefined;
  }

  $effect(() => {
    if (!dlg) return;
    if (shell.drawer && !dlg.open) dlg.showModal();
    else if (!shell.drawer && dlg.open) dlg.close();
  });

  function backdrop(e: MouseEvent) {
    if (e.target === dlg) shell.drawer = false;
  }

  // ---- edit mode ----

  function startEdit() {
    shell.editing = true;
    said = 'Editing the menu. Drag a handle or use the arrow keys on it; the eye hides an entry.';
  }

  function stopEdit(e?: Event) {
    // Done sits in the edit rows, which go away: keep the focus in the menu, on the lock (or the menu button on a rail)
    const head = (e?.currentTarget as HTMLElement | undefined)?.closest('nav')?.querySelector<HTMLElement>('.head');
    shell.editing = false;
    said = 'Menu saved on this device.';
    if (head && document.activeElement === e?.currentTarget) {
      void tick().then(() => (head.querySelector<HTMLElement>('.lock') ?? head.querySelector<HTMLElement>('button'))?.focus());
    }
  }

  function reset() {
    resetMenu();
    said = 'Menu back to its first order, nothing hidden.';
  }

  function placeWords(entry: MenuEntry, at: number) {
    const n = ordered(entry.group).length;
    return `${entry.label} moved to ${at + 1} of ${n}.`;
  }

  function keyMove(e: KeyboardEvent, entry: MenuEntry) {
    const delta = e.key === 'ArrowUp' ? -1 : e.key === 'ArrowDown' ? 1 : 0;
    if (delta === 0) return;
    e.preventDefault();
    const at = moveEntry(entry.key, delta);
    said = placeWords(entry, at);
    // the row was redrawn in its new place: keep the focus on its handle
    const handle = e.currentTarget as HTMLElement;
    queueMicrotask(() => handle.focus());
  }

  // a drag: from the handle, the row follows the pointer to the place under it.
  // The listeners sit on the window: the row is moved in the page while the
  // pointer is down, which would drop a capture held by the handle.
  let dragging = $state<string | null>(null);

  function dragStart(e: PointerEvent, entry: MenuEntry) {
    if (e.button !== 0) return;
    e.preventDefault();
    const list = (e.currentTarget as HTMLElement).closest('ul');
    if (!list) return;
    dragging = entry.key;
    const move = (ev: PointerEvent) => {
      const rows = [...list.querySelectorAll<HTMLElement>('[data-menu-row]')];
      const from = rows.findIndex((r) => r.dataset.menuRow === entry.key);
      let to = rows.findIndex((r) => {
        const b = r.getBoundingClientRect();
        return ev.clientY < b.top + b.height / 2;
      });
      if (to === -1) to = rows.length - 1;
      else if (to > from) to -= 1;
      if (from !== -1 && to !== from) moveEntry(entry.key, to - from);
    };
    const end = () => {
      removeEventListener('pointermove', move);
      removeEventListener('pointerup', end);
      removeEventListener('pointercancel', end);
      dragging = null;
      said = placeWords(entry, ordered(entry.group).findIndex((x) => x.key === entry.key));
    };
    addEventListener('pointermove', move);
    addEventListener('pointerup', end);
    addEventListener('pointercancel', end);
  }

  // hold the title for a moment to start editing (Home Assistant's gesture)
  let hold: ReturnType<typeof setTimeout> | null = null;
  function holdStart() {
    if (shell.editing) return;
    hold = setTimeout(startEdit, 600);
  }
  function holdEnd() {
    if (hold) clearTimeout(hold);
    hold = null;
  }
</script>

{#snippet link(entry: MenuEntry, short: boolean)}
  <li>
    <a
      href={entry.href}
      data-menu={entry.key}
      data-action={actionOf(entry)}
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

{#snippet editRow(entry: MenuEntry, help: string)}
  {@const off = shell.hidden.includes(entry.key)}
  <li class="edit-row" class:off class:dragging={dragging === entry.key} data-menu-row={entry.key}>
    <button
      class="icon-btn grip"
      type="button"
      aria-label={`Move ${entry.label}`}
      aria-describedby={help}
      onkeydown={(e) => keyMove(e, entry)}
      onpointerdown={(e) => dragStart(e, entry)}
    >
      <Icon name="grip" />
    </button>
    <span class="edit-name"><Icon name={entry.icon} /><span>{entry.label}</span></span>
    <button
      class="icon-btn"
      type="button"
      aria-label={off ? `Show ${entry.label}` : `Hide ${entry.label}`}
      aria-pressed={!off}
      onclick={() => {
        setHidden(entry.key, !off);
        said = off ? `${entry.label} shown.` : `${entry.label} hidden.`;
      }}
    >
      <Icon name={off ? 'eye-off' : 'eye'} />
    </button>
  </li>
{/snippet}

{#snippet bellPanel(id: string)}
  <div class="bell-panel" {id} role="region" aria-label="Notifications">
    {#if needs.count > 0 && needs.first}
      <!-- a full page load on purpose: the approval page gets its own page rules -->
      <a class="needs-link" href={approvalHref(needs.first)}>
        {needs.count === 1 ? '1 thing needs you' : `${needs.count} things need you`}
      </a>
    {:else}
      <p>Nothing waiting. More kinds of notice arrive here in a later stage.</p>
    {/if}
  </div>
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
    {:else if shell.layout === 'docked' && !editing}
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
    <!-- holding the title is a shortcut for the lock button beside it, which does the same -->
    <span
      class="brand"
      class:sr={short}
      role="presentation"
      onpointerdown={holdStart}
      onpointerup={holdEnd}
      onpointerleave={holdEnd}
      onpointercancel={holdEnd}
    >FlynnOS</span>
    {#if !short}
      <button
        class="icon-btn lock"
        type="button"
        aria-label={editing ? 'Done editing the menu' : 'Edit menu'}
        aria-pressed={editing}
        onclick={(e) => (editing ? stopEdit(e) : startEdit())}
      >
        <Icon name={editing ? 'unlock' : 'lock'} />
      </button>
    {/if}
  </div>
  {#if editing}
    <p class="edit-help" id={drawer ? 'menu-move-help-drawer' : 'menu-move-help'}>Drag a handle, or press it and use the up and down arrow keys. The eye hides an entry.</p>
    <ul aria-label="Main places, editing">
      {#each main as entry (entry.key)}{@render editRow(entry, drawer ? 'menu-move-help-drawer' : 'menu-move-help')}{/each}
    </ul>
    {#if more.length > 0}
      <p class="group">More</p>
      <ul aria-label="More, editing">
        {#each more as entry (entry.key)}{@render editRow(entry, drawer ? 'menu-move-help-drawer' : 'menu-move-help')}{/each}
      </ul>
    {/if}
    <div class="edit-acts">
      <button class="btn btn-quiet" type="button" onclick={reset}>Reset</button>
      <button class="btn btn-primary" type="button" onclick={(e) => stopEdit(e)}>Done</button>
    </div>
  {:else}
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
  {/if}
  <div class="spacer"></div>
  <ul class="foot">
    {#each foot as entry (entry.key)}{@render link(entry, short)}{/each}
    <li class="bell-row">
      <button
        class="bell"
        type="button"
        aria-expanded={bellOpen}
        aria-controls={drawer ? 'bell-panel-drawer' : 'bell-panel'}
        title={short ? 'Notifications' : undefined}
        onclick={() => (bellOpen = !bellOpen)}
      >
        <Icon name="bell" />
        <span class:sr={short}>Notifications</span>
        {#if needs.count > 0}
          <span class="badge" data-testid="bell-count">{needs.count}<span class="sr"> waiting</span></span>
        {/if}
      </button>
      {#if bellOpen && drawer}{@render bellPanel('bell-panel-drawer')}{/if}
    </li>
    <li>
      <a
        class="user"
        href={hrefFor('profile')}
        data-testid="menu-user"
        class:active={route.view === 'profile'}
        aria-current={route.view === 'profile' ? 'page' : undefined}
        title={short ? 'Flynn: profile' : undefined}
        onclick={goProfile}
      >
        <span class="avatar" aria-hidden="true">F</span>
        <span class:sr={short}>Flynn</span>
      </a>
    </li>
  </ul>
  <p class="sr" aria-live="polite">{said}</p>
{/snippet}

<nav
  bind:this={docked}
  class="sidebar docked"
  class:rail
  class:gone={shell.layout === 'hidden'}
  data-light={lit.state}
  aria-label="Main"
>
  {@render body(false)}
</nav>

<!-- the docked menu's bell opens its panel beside the menu (the menu itself scrolls, and would clip it) -->
{#if bellOpen && !shell.drawer && shell.layout !== 'hidden'}
  <div class="bell-float" class:rail>{@render bellPanel('bell-panel')}</div>
{/if}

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

  /* docked at the left on a big screen: open as wide as its longest entry
     (between a floor and a ceiling), or a narrow rail */
  .docked {
    position: fixed;
    z-index: 20;
    top: 0;
    bottom: 0;
    left: 0;
    width: max-content;
    min-width: var(--side-min);
    max-width: var(--side-max);
    overflow-x: hidden;
    border-right: 1px solid var(--line);
  }

  .docked.rail {
    width: var(--side-rail);
    min-width: 0;
    max-width: none;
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
    width: max-content;
    min-width: var(--side-min);
    max-width: min(var(--side-max), 85vw);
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
    gap: var(--sp-1);
    min-height: var(--top-h);
    /* the entries set the menu's width, not the title row */
    contain: inline-size;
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
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    font-weight: 650;
    font-size: var(--fs-m);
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
    /* the light's words never set the menu's width: the entries do */
    contain: inline-size;
    white-space: normal;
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

  .docked.gone {
    display: none;
  }

  .spacer {
    flex: 1;
    min-height: var(--sp-3);
  }

  .lock {
    margin-left: auto;
  }

  .rail .lock {
    display: none;
  }

  .foot {
    border-top: 1px solid var(--line);
    padding-top: var(--sp-2);
  }

  .bell {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    width: 100%;
    min-height: 44px;
    padding: 10px var(--sp-3);
    border: 0;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text-dim);
    text-align: left;
  }

  .bell:hover {
    color: var(--text);
  }

  .rail .bell {
    justify-content: center;
    padding: 10px 0;
    position: relative;
  }

  .bell-panel {
    margin: var(--sp-1) 0 var(--sp-2);
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    font-size: var(--fs-s);
    color: var(--text-dim);
    white-space: normal;
  }

  .bell-float {
    position: fixed;
    z-index: 25;
    left: calc(var(--side-open) + var(--sp-2));
    bottom: var(--sp-6);
    width: 16rem;
  }

  .bell-float.rail {
    left: calc(var(--side-rail) + var(--sp-2));
  }

  .bell-float .bell-panel {
    margin: 0;
    box-shadow: 0 8px 24px var(--scrim);
  }

  @media (max-width: 869.98px) {
    .bell-float {
      display: none;
    }
  }

  .needs-link {
    min-height: 44px;
    padding: 0;
    color: var(--needs);
    font-weight: 600;
  }

  .avatar {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 28px;
    height: 28px;
    border-radius: 50%;
    background: var(--live-soft);
    color: var(--live);
    font-weight: 700;
    font-size: var(--fs-s);
  }

  .user {
    color: var(--text);
  }

  .edit-help {
    /* a sentence: it wraps to the menu's width, never sets it */
    contain: inline-size;
    padding: 0 var(--sp-2);
    font-size: var(--fs-s);
    color: var(--text-dim);
    white-space: normal;
  }

  .edit-row {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    min-height: 44px;
    border-radius: var(--radius-s);
  }

  .edit-row.dragging {
    background: var(--live-soft);
  }

  .edit-row.off .edit-name {
    color: var(--text-faint);
    text-decoration: line-through;
  }

  .edit-name {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--text);
    overflow: hidden;
    white-space: nowrap;
  }

  .grip {
    touch-action: none;
    cursor: grab;
  }

  .edit-acts {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
    padding: var(--sp-2) 0;
  }
</style>
