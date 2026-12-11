<script lang="ts" generics="T">
  // Rows of fixed height, only the ones on screen (plus a few) in the page.
  // Used by both layouts of the Views screen, so a long list or a
  // 5,000-row table stays light. Ported from the iPhone trial's VirtualList.
  //
  // `layout` decides the roles: a list is list/listitem, a table is
  // table/row/columnheader/cell (the row snippet draws the cells and gives
  // them role="cell"). The row that holds focus stays rendered when it
  // scrolls out of the window, so recycling never drops focus.
  import { tick, type Snippet } from 'svelte';

  interface Props {
    items: readonly T[];
    rowHeight: number;
    label: string;
    layout: 'list' | 'table';
    /** Stable key per item: a row keeps its DOM node (and focus) while it stays rendered. */
    itemKey: (item: T) => string;
    /** CSS grid-template-columns for the header and every row. */
    columns?: string;
    /** The narrowest the rows may get; the scroller scrolls sideways below it. */
    minWidth?: number;
    overscan?: number;
    /** The list starts at the top when this changes (another kind, view, filter or search), not when the same rows refresh. */
    resetKey?: string;
    /** Rows that take the arrow keys (default: all). A row that is only a heading says no, and the arrows step over it. */
    stop?: (item: T) => boolean;
    header?: Snippet;
    row: Snippet<[T, number]>;
  }
  let { items, rowHeight, label, layout, itemKey, columns = '1fr', minWidth = 0, overscan = 8, resetKey = '', stop, header, row }: Props = $props();

  let scroller = $state<HTMLDivElement>();
  let scrollTop = $state(0);
  let viewport = $state(600);
  let focusedIndex = $state<number | null>(null);

  const first = $derived(Math.max(0, Math.floor(scrollTop / rowHeight) - overscan));
  const last = $derived(Math.min(items.length, Math.ceil((scrollTop + viewport) / rowHeight) + overscan));
  const indices = $derived.by(() => {
    const out: number[] = [];
    for (let i = first; i < last; i++) out.push(i);
    if (focusedIndex !== null && focusedIndex < items.length && (focusedIndex < first || focusedIndex >= last)) {
      out.push(focusedIndex);
    }
    return out;
  });

  // a different set of rows starts at the top; a refresh of the same set
  // (the index changed in the background) keeps the place
  let lastKey: string | null = null;
  $effect(() => {
    const k = resetKey;
    if (lastKey !== null && lastKey !== k && scroller) scroller.scrollTop = 0;
    lastKey = k;
  });

  function onFocusIn(e: FocusEvent) {
    const idx = (e.target as HTMLElement).closest<HTMLElement>('[data-index]')?.dataset.index;
    focusedIndex = idx === undefined ? null : Number(idx);
  }

  function onFocusOut(e: FocusEvent) {
    const next = e.relatedTarget as HTMLElement | null;
    if (!next || !scroller?.contains(next)) focusedIndex = null;
  }

  // Up and Down move between rows (Tab also works); Home and End jump to the ends.
  async function onKey(e: KeyboardEvent) {
    if (focusedIndex === null || !scroller) return;
    if ((e.target as HTMLElement).closest('[data-head]')) return;
    let target = focusedIndex;
    if (e.key === 'ArrowDown') target += 1;
    else if (e.key === 'ArrowUp') target -= 1;
    else if (e.key === 'Home') target = 0;
    else if (e.key === 'End') target = items.length - 1;
    else return;
    e.preventDefault();
    target = Math.max(0, Math.min(items.length - 1, target));
    if (stop) {
      const step = e.key === 'ArrowUp' || e.key === 'End' ? -1 : 1;
      while (target >= 0 && target < items.length && !stop(items[target] as T)) target += step;
      // nothing to stop on in that direction: stay
      if (target < 0 || target >= items.length) return;
    }
    const top = target * rowHeight;
    const headH = scroller.querySelector<HTMLElement>('[data-head]')?.offsetHeight ?? 0;
    if (top < scroller.scrollTop) scroller.scrollTop = top;
    else if (top + rowHeight > scroller.scrollTop + scroller.clientHeight - headH) {
      scroller.scrollTop = top + rowHeight - scroller.clientHeight + headH;
    }
    focusedIndex = target;
    await tick();
    scroller.querySelector<HTMLElement>(`[data-index="${target}"] a`)?.focus();
  }
</script>

<!-- A scrollable region must be keyboard-reachable (WCAG 2.1.1), so it takes tabindex; the
     key handler only adds row-to-row arrows on top of Tab. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
  class="scroller"
  bind:this={scroller}
  bind:clientHeight={viewport}
  onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}
  onfocusin={onFocusIn}
  onfocusout={onFocusOut}
  onkeydown={onKey}
  role={layout}
  aria-label={label}
  aria-rowcount={layout === 'table' ? items.length + (header ? 1 : 0) : undefined}
  tabindex="0"
  data-virtual={layout}
>
  <div class="inner" style:min-width={minWidth ? `${minWidth}px` : undefined}>
    {#if header}
      <div class="head" role="row" aria-rowindex={1} data-head style:grid-template-columns={columns}>
        {@render header()}
      </div>
    {/if}
    <div class="space" style:height="{items.length * rowHeight}px">
      {#each indices as index (itemKey(items[index] as T))}
        <div
          class="row"
          role={layout === 'list' ? 'listitem' : 'row'}
          data-index={index}
          data-row
          aria-rowindex={layout === 'table' ? index + 1 + (header ? 1 : 0) : undefined}
          aria-posinset={layout === 'list' ? index + 1 : undefined}
          aria-setsize={layout === 'list' ? items.length : undefined}
          style:height="{rowHeight}px"
          style:transform="translateY({index * rowHeight}px)"
          style:grid-template-columns={columns}
        >
          {@render row(items[index] as T, index)}
        </div>
      {/each}
    </div>
  </div>
</div>

<style>
  .scroller {
    height: 100%;
    overflow: auto;
    position: relative;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    contain: strict;
    -webkit-overflow-scrolling: touch;
  }

  .inner {
    position: relative;
  }

  .head {
    position: sticky;
    top: 0;
    z-index: 2;
    display: grid;
    gap: var(--sp-3);
    align-items: center;
    padding: 0 var(--sp-3);
    min-height: 44px;
    background: var(--ink-3);
    border-bottom: 1px solid var(--line);
  }

  .space {
    position: relative;
  }

  .row {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    display: grid;
    gap: var(--sp-3);
    align-items: center;
    padding: 0 var(--sp-3);
    border-bottom: 1px solid var(--line);
    background: var(--ink-2); /* solid, so the page grid does not run through the text */
    will-change: transform;
  }

  .row:hover {
    background: var(--ink-3);
  }
</style>
