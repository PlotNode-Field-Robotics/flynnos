<script lang="ts">
  // One list, two skins: the floating glass sidebar on a desktop and the
  // bottom bar on a phone. Which one shows is decided by CSS alone.
  import Icon from './Icon.svelte';
  import { light, lightNow } from './light.svelte';
  import { lightWords } from './lightState';
  import { NAV_VIEWS, hrefFor, linkClick, route, type NavView } from './router.svelte';

  const LABELS: Record<NavView, string> = {
    home: 'Home',
    search: 'Search',
    capture: 'Capture',
    assets: 'Assets',
    more: 'More',
  };

  let { variant }: { variant: 'sidebar' | 'bar' } = $props();

  // the Security, Work, Decisions, Loops, Review, Recent changes, Views and GitHub pages live under More, so More stays lit there
  const current = $derived(
    route.view === 'security' ||
      route.view === 'work' ||
      route.view === 'decisions' ||
      route.view === 'loops' ||
      route.view === 'review' ||
      route.view === 'changes' ||
      route.view === 'index' ||
      route.view === 'views' ||
      route.view === 'github' ||
      route.view === 'help'
      ? 'more'
      : route.view,
  );

  // Light as status (FT-263): the edge, the words and the badge all follow the
  // same real answer. The edge flashes once when that answer changes, and never
  // otherwise; with reduced motion it never flashes at all.
  const lit = $derived(lightNow());
  const words = $derived(lightWords(lit));
</script>

<nav class={variant} data-light={lit.state} aria-label={variant === 'sidebar' ? 'Main' : 'Main (bottom bar)'}>
  {#key light.pulse}
    <span class="edge" class:flash={light.pulse > 0} aria-hidden="true"></span>
  {/key}
  {#if variant === 'sidebar'}
    <div class="brand"><span class="dot" aria-hidden="true"></span>FlynnOS</div>
    <a
      class="status"
      href={hrefFor('home')}
      data-testid="light-status"
      onclick={(e) => linkClick(e, 'home')}
    >
      <span class="mark" aria-hidden="true"></span>
      <span>{words}</span>
    </a>
  {/if}
  <ul>
    {#each NAV_VIEWS as v (v)}
      <li>
        <a
          href={hrefFor(v)}
          data-action={`nav.${v}`}
          class:active={current === v}
          aria-current={current === v ? 'page' : undefined}
          onclick={(e) => linkClick(e, v)}
        >
          <Icon name={v} />
          <span>{LABELS[v]}</span>
          {#if v === 'home' && lit.state === 'needs'}
            <span class="badge" data-testid="light-badge">{lit.count}<span class="sr"> need a look</span></span>
          {/if}
        </a>
      </li>
    {/each}
  </ul>
</nav>

<style>
  nav {
    background: var(--glass-solid);
    border: 1px solid var(--line);
  }

  @supports (backdrop-filter: blur(1px)) {
    nav {
      background: var(--glass-bg);
      backdrop-filter: var(--glass-blur);
    }
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  a {
    display: flex;
    align-items: center;
    color: var(--text-dim);
    transition: color var(--t-fast) var(--ease);
  }

  a.active {
    color: var(--live);
  }

  a:hover {
    color: var(--text);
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
    background: var(--edge);
  }

  nav[data-light='needs'] .edge {
    box-shadow: 0 0 14px var(--needs-soft);
  }

  nav[data-light='stale'] .edge {
    background: repeating-linear-gradient(var(--text-faint) 0 6px, transparent 6px 10px);
  }

  .sidebar .edge {
    left: 0;
    top: var(--sp-4);
    bottom: var(--sp-4);
    width: 3px;
    border-radius: 0 3px 3px 0;
  }

  .bar .edge {
    top: 0;
    left: var(--sp-4);
    right: var(--sp-4);
    height: 3px;
    border-radius: 0 0 3px 3px;
  }

  nav[data-light='stale'].bar .edge {
    background: repeating-linear-gradient(90deg, var(--text-faint) 0 6px, transparent 6px 10px);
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
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
    color: var(--text);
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
    padding: 0 6px;
    border-radius: 10px;
    background: var(--needs);
    color: var(--ink);
    font-size: 12px;
    font-weight: 700;
    text-align: center;
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  /* desktop: floating sidebar */
  .sidebar {
    position: fixed;
    z-index: 20;
    top: var(--sp-4);
    bottom: var(--sp-4);
    left: var(--sp-4);
    width: var(--sidebar-w);
    border-radius: var(--radius);
    padding: var(--sp-4) var(--sp-3);
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .brand {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 0 var(--sp-3);
    font-weight: 650;
    font-size: var(--fs-l);
  }

  .dot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--live);
  }

  .sidebar ul {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .sidebar a {
    gap: var(--sp-3);
    /* a touch target is 44px on the desktop sidebar too (touchscreen laptops) */
    min-height: 44px;
    padding: 10px var(--sp-3);
    border-radius: var(--radius-s);
  }

  .sidebar a.active {
    background: var(--live-soft);
  }

  /* phone: bottom bar */
  .bar {
    position: fixed;
    z-index: 20;
    left: 0;
    right: 0;
    bottom: 0;
    padding-bottom: var(--safe-b);
    border-width: 1px 0 0;
  }

  .bar ul {
    display: grid;
    grid-template-columns: repeat(5, 1fr);
    height: var(--bar-h);
  }

  .bar a {
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    height: 100%;
    font-size: var(--fs-xs);
  }

  .bar li {
    min-width: 0;
  }

  @media (max-width: 899.98px) {
    .sidebar {
      display: none;
    }
  }

  @media (min-width: 900px) {
    .bar {
      display: none;
    }
  }
</style>
