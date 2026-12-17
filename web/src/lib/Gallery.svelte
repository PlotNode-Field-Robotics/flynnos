<script lang="ts">
  // The gallery layout: a responsive grid of cards (title, kind, status, tags).
  // The grid is windowed by rows of cards: the rows are cut to fit the width
  // and only the ones on screen are in the page, so thousands of items stay
  // light. A card is one link to the item.
  //
  // There are no pictures: the item index carries none, so a card draws none
  // and says nothing about one (RL-16). The seam for later is the top of the
  // card: a column of type `thumb`, once the index can hold one, would draw
  // there. It is not built.
  import type { IndexItem } from './localIndex.svelte';
  import { cardsPerRow, chunk } from './viewsLayouts';
  import VirtualRows from './VirtualRows.svelte';

  interface Props {
    rows: readonly IndexItem[];
    href: (id: string) => string;
    label: string;
    resetKey: string;
  }
  let { rows, href, label, resetKey }: Props = $props();

  /** The narrowest a card gets, the gap between cards, and the grid's side padding (VirtualRows': 12px each side). */
  const CARD = 200;
  const GAP = 12;
  const SIDES = 24;
  /** Tags shown on a card; the rest are a count. */
  const TAGS = 3;

  let width = $state(0);
  // the scroller has a 1px border each side
  const per = $derived(cardsPerRow(Math.max(0, width - 2 - SIDES), CARD, GAP));
  const lines = $derived(chunk(rows, per));
  const template = $derived(`repeat(${per}, minmax(0, 1fr))`);
  const tags = (i: IndexItem) => i.tags.slice(0, TAGS);
</script>

<div class="fit" bind:clientWidth={width}>
  <VirtualRows
    layout="list"
    items={lines}
    {resetKey}
    rowHeight={144}
    {label}
    itemKey={(l: IndexItem[]) => `${per}:${l[0]?.id ?? ''}`}
    columns={template}
    {row}
  />
</div>

{#snippet row(line: IndexItem[])}
  {#each line as i (i.id)}
    <a class="card" href={href(i.id)} data-gallery-card={i.id}>
      <span class="kicker">{i.id} · {i.kind}</span>
      <span class="title">{i.title || '(untitled)'}</span>
      <span class="foot">
        {#if i.status}<span class="pill">{i.status}</span>{/if}
        {#each tags(i) as t (t)}<span class="tag">{t}</span>{/each}
        {#if i.tags.length > TAGS}<span class="tag">+{i.tags.length - TAGS}</span>{/if}
      </span>
    </a>
  {/each}
{/snippet}

<style>
  .fit {
    height: 100%;
    min-width: 0;
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    align-self: stretch;
    margin: 6px 0;
    padding: var(--sp-3);
    min-width: 0;
    min-height: 44px;
    overflow: hidden;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-3);
    color: var(--text);
  }

  .card:hover {
    border-color: var(--live);
  }

  .kicker {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    color: var(--text-dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .title {
    flex: 1 1 auto;
    min-height: 0;
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    font-weight: 600;
  }

  .foot {
    display: flex;
    flex-wrap: nowrap;
    gap: var(--sp-1);
    overflow: hidden;
    font-size: var(--fs-s);
  }

  .pill,
  .tag {
    padding: 0 var(--sp-2);
    border-radius: 999px;
    border: 1px solid var(--line-strong);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }

  .tag {
    color: var(--text-dim);
  }
</style>
