<script lang="ts">
  // The timeline layout: the rows by day (a heading, then that day's items),
  // newest first unless the view sorts the date column the other way. Heading
  // and item rows are one flat list in the windowed scroller, so thousands of
  // rows stay light. The day is the one `day()` reads (fixed, the same
  // everywhere); an item with no date goes last, under a heading that says so.
  import type { IndexItem } from './localIndex.svelte';
  import { timelineEntries, type TimelineEntry } from './viewsLayouts';
  import VirtualRows from './VirtualRows.svelte';

  interface Props {
    rows: readonly IndexItem[];
    /** The item's day, or null when it has none in the column used. */
    dateOf: (item: IndexItem) => string | null;
    dir: 'asc' | 'desc';
    href: (id: string) => string;
    label: string;
    resetKey: string;
  }
  let { rows, dateOf, dir, href, label, resetKey }: Props = $props();

  const entries = $derived(timelineEntries(rows, dateOf, dir));
  const meta = (i: IndexItem) => [i.id, i.kind, i.status].filter(Boolean).join(' · ');
</script>

<VirtualRows
  layout="list"
  items={entries}
  {resetKey}
  rowHeight={56}
  {label}
  itemKey={(e: TimelineEntry) => e.key}
  columns="minmax(0,1fr)"
  stop={(e: TimelineEntry) => e.type === 'item'}
  {row}
/>

{#snippet row(e: TimelineEntry)}
  {#if e.type === 'day'}
    <h3 class="day" data-day={e.day ?? 'none'}>
      {e.day ?? 'No date'}
      <span class="count">{e.count} {e.count === 1 ? 'item' : 'items'}</span>
    </h3>
  {:else}
    <a class="entry" href={href(e.item.id)} data-entry={e.item.id}>
      <span class="title">{e.item.title || '(untitled)'}</span>
      <span class="meta">{meta(e.item)}</span>
    </a>
  {/if}
{/snippet}

<style>
  .day {
    margin: 0;
    font-size: var(--fs-m);
    color: var(--text);
    font-family: var(--font-mono);
  }

  .count {
    margin-left: var(--sp-2);
    font-size: var(--fs-s);
    font-weight: 400;
    color: var(--text-dim);
    font-family: var(--font);
  }

  .entry {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    height: 100%;
    min-height: 44px;
    min-width: 0;
    color: var(--text);
  }

  .title,
  .meta {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .meta {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
