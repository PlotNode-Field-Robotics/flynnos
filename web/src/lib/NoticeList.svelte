<script lang="ts">
  // The Notifications rows (FT-541): one row per waiting thing, each opening
  // its item or screen. Drawn on the Notifications page (a phone) and in the
  // centred Notifications box (a big screen, Sidebar.svelte).
  import { noRowsText, noticesOpen, notices, type Notice } from './notifications.svelte';
  import NoticeActions from './NoticeActions.svelte';
  import { acts, undoChange } from './noticeActions.svelte';
  import { waited } from './noticeDays';
  import { navigate, openItem } from './router.svelte';

  let { onopen }: { onopen?: () => void } = $props();
  const rows = $derived(notices());

  function closed() {
    noticesOpen.box = false;
    onopen?.();
  }

  /** A row: its item or screen in place; an approval loads its own page (it has its own page rules). */
  function open(e: MouseEvent, n: Notice) {
    if (n.open === 'page') return;
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    if ('item' in n.open) openItem(e, n.open.item);
    else {
      e.preventDefault();
      navigate(n.open.view);
    }
    closed();
  }
</script>

<div role="region" aria-label="Notifications">
{#each acts.undos as u (u.id)}
  <p class="undo" role="status">
    <span>{u.text}</span>
    <button type="button" class="btn" aria-label={`Undo ${u.id}`} onclick={() => undoChange(u.id)}>Undo</button>
  </p>
{/each}
{#if acts.failed}<p class="undo" role="alert">{acts.failed}</p>{/if}
{#if rows.length > 0}
  <ul class="notices" data-testid="notices">
    {#each rows as n (n.key)}
      <li>
        <a class="notice" href={n.href} data-notice={n.key} onclick={(e) => open(e, n)}>
          <span class="n-title">{n.title}</span>
          {#if n.detail}<span class="n-detail">{n.detail}</span>{/if}
          {#if n.item?.since_ms}<span class="n-detail">{waited(n.item.since_ms)}</span>{/if}
        </a>
        {#if n.item?.v}<NoticeActions row={n.item} onopen={closed} />{/if}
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

  .undo {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-2);
  }

  .undo .btn {
    min-height: 44px;
  }

  .quiet {
    color: var(--text-dim);
  }
</style>
