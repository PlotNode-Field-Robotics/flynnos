<script lang="ts">
  // One list, two skins: the floating glass sidebar on a desktop and the
  // bottom bar on a phone. Which one shows is decided by CSS alone.
  import Icon from './Icon.svelte';
  import { NAV_VIEWS, hrefFor, linkClick, route, type NavView } from './router.svelte';

  const LABELS: Record<NavView, string> = {
    home: 'Home',
    search: 'Search',
    capture: 'Capture',
    assets: 'Assets',
    more: 'More',
  };

  let { variant }: { variant: 'sidebar' | 'bar' } = $props();

  // the Security and Review pages live under More, so More stays lit there
  const current = $derived(route.view === 'security' || route.view === 'review' ? 'more' : route.view);
</script>

<nav class={variant} aria-label={variant === 'sidebar' ? 'Main' : 'Main (bottom bar)'}>
  {#if variant === 'sidebar'}
    <div class="brand"><span class="dot" aria-hidden="true"></span>FlynnOS</div>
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
    font-size: 12px;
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
