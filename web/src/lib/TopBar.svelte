<script lang="ts">
  // The top bar of every signed-in screen (FT-541), 56 px like Home
  // Assistant's: the menu button (below 870 px, where the side menu is a
  // drawer), Back (on a sub-page only), the screen's title, then at the right the
  // "Show me" pointer (only while Claude's show is in play), the ? (this
  // screen's GEM page, FT-713), Capture and Search (the + opens the Capture
  // dialog, CaptureDialog.svelte).
  import { openCapture } from './capture.svelte';
  import FollowMark from './FollowMark.svelte';
  import Icon from './Icon.svelte';
  import { light, lightNow } from './light.svelte';
  import { MENU, litKey } from './menu';
  import { goBack, navigate, navigateHref, route, screenOf, upOf } from './router.svelte';
  import { shell } from './shell.svelte';
  import Toolbar from './Toolbar.svelte';

  // The Commands button is hidden, not deleted (FT-541 audit): the palette and
  // its Cmd K shortcut stay. Set this to true to bring the button back (and
  // palette.open's `touch` back to 'button' in globalActions.ts).
  const SHOW_COMMANDS = false;

  // Back only where it is needed (FT-541 audit 2): on a sub-page (an item,
  // Profile, Notifications), never on a top place like Tickets or Codex. No
  // Forward button: the browser's own does that.
  const back = $derived(upOf(route.view) !== null);

  const screen = $derived(screenOf(route.view));
  function openHelp(e: MouseEvent) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    // a form with something typed objects to a page being left; ask it, as closing the tab would
    const free = dispatchEvent(new Event('beforeunload', { cancelable: true }));
    if (free || confirm('Leave this page? What you typed here is lost.')) navigateHref(helpHref);
  }

  // Light as status (FT-263) where the side menu is out of sight (a phone): the
  // bar's bottom edge in the state's colour; the drawer and Home carry the words
  const lit = $derived(lightNow());
  // the lit menu entry names the screen (Tickets, not Views); an item page
  // names its item; a screen with no entry and no label says what it is from its file
  const entry = $derived.by(() => {
    const key = litKey();
    return MENU.find((e) => e.key === key && e.screen === route.view);
  });
  // every screen has a GEM page under its own id (gem-check sees to that); a
  // menu entry may name a better one (Codex shares the Tickets screen)
  const helpHref = $derived(screen ? `/help?p=${entry?.help ?? `web-screen/${screen.id}`}` : '/help');
  const title = $derived(
    route.view === 'item' && route.id
      ? route.id
      : (entry?.label ?? screen?.label ?? screen?.title ?? (route.view === null ? 'Not found' : '')),
  );
</script>

<header class="topbar" class:always={shell.layout === 'hidden'} data-light={lit.state}>
  {#key light.pulse}
    <span class="edge" data-light-edge class:flash={light.pulse > 0} aria-hidden="true"></span>
  {/key}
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
  {#if back}
    <button class="icon-btn" type="button" aria-label="Back" data-testid="top-back" onclick={goBack}>
      <Icon name="back" />
    </button>
  {/if}
  <p class="title" data-testid="top-title">{title}</p>
  <FollowMark />
  <a class="icon-btn" href={helpHref} aria-label="Help for this screen" title="Help for this screen" data-testid="top-help" onclick={openHelp}>
    <Icon name="help" />
  </a>
  <button class="icon-btn" type="button" aria-label="Capture" data-action="capture.open" onclick={openCapture}>
    <Icon name="capture" />
  </button>
  <button class="icon-btn" type="button" aria-label="Search" data-action="nav.search" onclick={() => navigate('search')}>
    <Icon name="search" />
  </button>
  {#if SHOW_COMMANDS}<Toolbar label="Everywhere" ids={['palette.open']} />{/if}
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

  /* the light's edge along the bottom of the bar, below 870 px only */
  .topbar {
    --edge: var(--line-strong);
  }

  .topbar[data-light='ok'] {
    --edge: var(--up);
  }

  .topbar[data-light='needs'] {
    --edge: var(--needs);
  }

  .topbar[data-light='stale'] {
    --edge: var(--text-faint);
  }

  .edge {
    position: absolute;
    left: var(--sp-4);
    right: var(--sp-4);
    bottom: -1px;
    height: 3px;
    border-radius: 3px 3px 0 0;
    background: var(--edge);
  }

  .topbar[data-light='needs'] .edge {
    box-shadow: 0 0 14px var(--needs-soft);
  }

  .topbar[data-light='stale'] .edge {
    background: repeating-linear-gradient(90deg, var(--text-faint) 0 6px, transparent 6px 10px);
  }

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

  .menu,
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

  .menu:hover,
  .icon-btn:hover {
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
    .topbar:not(.always) .menu,
    .topbar:not(.always) .edge {
      display: none;
    }

    .topbar:not(.always) {
      padding-left: var(--sp-5);
    }
  }
</style>
