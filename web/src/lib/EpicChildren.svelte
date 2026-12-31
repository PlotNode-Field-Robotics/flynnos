<script lang="ts">
  // What an epic is made of (N12): how many are done, the open ones first, the
  // finished ones folded away. A canceled child is not part of the count.
  import KindIcon from './KindIcon.svelte';
  import StatusPill from './StatusPill.svelte';
  import type { ChildCount, ItemPeer } from './item';
  import { itemHref, openItem } from './router.svelte';
  import { TONE } from './ticketEdit';

  let { list, counts }: { list: ItemPeer[]; counts?: ChildCount } = $props();
  const canceled = (c: ItemPeer) => !!c.status && TONE[c.status] === 'canceled';
  const open = $derived(list.filter((c) => !c.closed));
  const shut = $derived(list.filter((c) => c.closed));
  // the server counts every child; the list it sends is capped
  const done = $derived(counts?.done ?? shut.filter((c) => !canceled(c)).length);
  const total = $derived(counts?.total ?? open.length + done);
  const all = $derived(counts?.all ?? list.length);
  const shutAll = $derived(counts ? counts.all - counts.open : shut.length);
</script>

{#snippet rows(some: ItemPeer[])}
  <ul>
    {#each some as c (c.id)}
      <li data-testid="child-row">
        <a href={itemHref(c.id)} onclick={(e) => openItem(e, c.id)}>
          <KindIcon kind={c.kind} />
          <span class="mono id">{c.id}</span>
          <span class="title">{c.title ?? c.kind}</span>
          <StatusPill kind={c.kind} status={c.status} closed={c.closed} />
        </a>
      </li>
    {/each}
  </ul>
{/snippet}

<section aria-labelledby="h-children" data-testid="children">
  <h2 id="h-children">Children</h2>
  <p class="count" data-testid="children-count">{done} of {total} done</p>
  <progress max={total || 1} value={done} aria-label="Children done"></progress>
  {#if all > list.length}
    <p class="count" data-testid="children-capped">Showing {list.length} of {all} children, open ones first</p>
  {/if}
  {@render rows(open)}
  {#if shut.length}
    <details>
      <summary>Closed ({shutAll})</summary>
      {@render rows(shut)}
    </details>
  {/if}
</section>

<style>
  h2 {
    margin: 0;
    font-size: var(--fs-m);
  }

  .count {
    margin: var(--sp-1) 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  progress {
    display: block;
    width: 100%;
    height: 6px;
    accent-color: var(--live);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  a {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    border-bottom: 1px solid var(--line);
    color: inherit;
    text-decoration: none;
  }

  .id {
    font-size: var(--fs-xs);
    color: var(--text-faint);
    white-space: nowrap;
  }

  .title {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  summary {
    cursor: pointer;
    min-height: 44px;
    display: flex;
    align-items: center;
    color: var(--text-dim);
  }
</style>
