<script lang="ts">
  // The top bar of every signed-in screen (FT-541), 56 px like Home
  // Assistant's: the menu button (below 870 px, where the side menu is a
  // drawer), the screen's title, then the actions that work everywhere.
  import Icon from './Icon.svelte';
  import { MENU, currentKey } from './menu';
  import { route, screenOf } from './router.svelte';
  import { shell } from './shell.svelte';
  import Toolbar from './Toolbar.svelte';

  const screen = $derived(screenOf(route.view));
  // the lit menu entry names the screen (Tickets, not Views); an item page
  // names its item; a screen with no entry and no label says what it is from its file
  const entry = $derived.by(() => {
    const key = currentKey(route.view, route.view === null ? '' : location.search, shell.picked);
    return MENU.find((e) => e.key === key && e.screen === route.view);
  });
  const title = $derived(
    route.view === 'item' && route.id
      ? route.id
      : (entry?.label ?? screen?.label ?? screen?.title ?? (route.view === null ? 'Not found' : '')),
  );
</script>

<header class="topbar">
  <button
    class="menu"
    type="button"
    aria-label="Open menu"
    aria-expanded={shell.drawer}
    data-testid="menu-button"
    onclick={() => (shell.drawer = true)}
  >
    <Icon name="menu" />
  </button>
  <p class="title" data-testid="top-title">{title}</p>
  <Toolbar label="Everywhere" ids={['palette.open']} />
</header>

<style>
  .topbar {
    position: sticky;
    top: 0;
    z-index: 15;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: calc(var(--top-h) + var(--safe-t));
    padding: var(--safe-t) var(--sp-3) 0;
    border-bottom: 1px solid var(--line);
    background: var(--glass-solid);
  }

  @supports (backdrop-filter: blur(1px)) {
    .topbar {
      background: var(--glass-bg);
      backdrop-filter: var(--glass-blur);
    }
  }

  .menu {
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

  .menu:hover {
    color: var(--text);
    background: var(--ink-3);
  }

  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-l);
    font-weight: 600;
  }

  /* the docked side menu has its own button on a big screen */
  @media (min-width: 870px) {
    .menu {
      display: none;
    }

    .topbar {
      padding-left: var(--sp-5);
    }
  }
</style>
