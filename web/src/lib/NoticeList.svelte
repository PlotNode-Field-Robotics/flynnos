<script lang="ts">
  // The Notifications rows (FT-541): one row per waiting thing, each opening
  // its item or screen. Drawn on the Notifications page (a phone) and in the
  // centred Notifications box (a big screen, Sidebar.svelte).
  import { noRowsText, noticesOpen, notices, type Notice } from './notifications.svelte';
  import { navigate, openItem } from './router.svelte';

  let { onopen }: { onopen?: () => void } = $props();
  const rows = $derived(notices());

  /** A row: its item or screen in place; an approval loads its own page (it has its own page rules). */
  function open(e: MouseEvent, n: Notice) {
    if (n.open === 'page') return;
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    if ('item' in n.open) openItem(e, n.open.item);
    else {
      e.preventDefault();
      navigate(n.open.view);
    }
    noticesOpen.box = false;
    onopen?.();
  }
</script>

<div role="region" aria-label="Notifications">
{#if rows.length > 0}
  <ul class="notices" data-testid="notices">
    {#each rows as n (n.key)}
      <li>
        <a class="notice" href={n.href} data-notice={n.key} onclick={(e) => open(e, n)}>
          <span class="n-title">{n.title}</span>
          {#if n.detail}<span class="n-detail">{n.detail}</span>{/if}
        </a>
      </li>
    {/each}
  </ul>
{:else}
  <p class="quiet">{noRowsText()}</p>
{/if}
</div>

<style>
  .notices {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .notices li + li {
    border-top: 1px solid var(--line);
  }

  .notice {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    min-height: 44px;
    padding: var(--sp-3) var(--sp-2);
    color: var(--text);
    text-decoration: none;
    border-radius: var(--radius-s);
  }

  .notice:hover {
    background: var(--ink-3);
  }

  .notice:hover .n-title {
    color: var(--live);
  }

  .n-title {
    font-weight: 600;
    overflow-wrap: anywhere;
  }

  .n-detail {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  .quiet {
    color: var(--text-dim);
  }
</style>
