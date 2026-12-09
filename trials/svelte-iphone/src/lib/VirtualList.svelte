<script lang="ts" generics="T">
  import { tick, type Snippet } from "svelte";

  type Props = {
    items: readonly T[];
    rowHeight: number;
    label: string;
    /** Stable key per item: a row keeps its DOM node (and focus) while it stays rendered. */
    itemKey: (item: T) => string;
    /** CSS grid-template-columns for the header and every row. */
    columns?: string;
    overscan?: number;
    header?: Snippet;
    /** Renders the cells of one row (role="cell" elements). */
    row: Snippet<[T, number]>;
    /** Row index to scroll to; changing it scrolls. */
    scrollTo?: number | null;
    /** Called after a scrollTo has been applied. */
    onscrolled?: () => void;
  };
  let {
    items,
    rowHeight,
    label,
    itemKey,
    columns = "72px 1fr auto",
    overscan = 8,
    header,
    row,
    scrollTo = null,
    onscrolled,
  }: Props = $props();

  let scroller = $state<HTMLDivElement>();
  let scrollTop = $state(0);
  let viewport = $state(600);
  // The row that holds focus stays rendered even when scrolled out of the window,
  // so recycling the window never drops focus to the page.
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

  // Jumping to a row is an external command, so an effect is right here
  // (it drives the DOM, it does not compute a value).
  $effect(() => {
    if (scrollTo !== null && scroller) {
      scroller.scrollTop = scrollTo * rowHeight;
      onscrolled?.();
    }
  });

  function onFocusIn(e: FocusEvent) {
    const idx = (e.target as HTMLElement).closest<HTMLElement>("[data-index]")?.dataset.index;
    focusedIndex = idx === undefined ? null : Number(idx);
  }

  function onFocusOut(e: FocusEvent) {
    const next = e.relatedTarget as HTMLElement | null;
    if (!next || !scroller?.contains(next)) focusedIndex = null;
  }

  // Up and Down move between rows (Tab also works); Home and End jump to the ends.
  async function onKey(e: KeyboardEvent) {
    if (focusedIndex === null || !scroller) return;
    let target = focusedIndex;
    if (e.key === "ArrowDown") target += 1;
    else if (e.key === "ArrowUp") target -= 1;
    else if (e.key === "Home") target = 0;
    else if (e.key === "End") target = items.length - 1;
    else return;
    e.preventDefault();
    target = Math.max(0, Math.min(items.length - 1, target));
    const top = target * rowHeight;
    const headH = scroller.querySelector<HTMLElement>("[data-head]")?.offsetHeight ?? 0;
    if (top < scroller.scrollTop) scroller.scrollTop = top;
    else if (top + rowHeight > scroller.scrollTop + scroller.clientHeight - headH)
      scroller.scrollTop = top + rowHeight - scroller.clientHeight + headH;
    focusedIndex = target;
    await tick();
    scroller.querySelector<HTMLElement>(`[data-index="${target}"] button, [data-index="${target}"] a`)?.focus();
  }
</script>

<!-- A scrollable region must be keyboard-reachable (WCAG 2.1.1), so it takes tabindex; the
     key handler only adds row-to-row arrows on top of Tab. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  class="scroller"
  bind:this={scroller}
  bind:clientHeight={viewport}
  onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}
  onfocusin={onFocusIn}
  onfocusout={onFocusOut}
  onkeydown={onKey}
  role="table"
  aria-label={label}
  aria-rowcount={items.length + (header ? 1 : 0)}
  tabindex="0"
  data-testid="virtual-scroller"
>
  {#if header}
    <div class="head" role="row" aria-rowindex={1} data-head style:grid-template-columns={columns}>
      {@render header()}
    </div>
  {/if}
  <div class="space" style:height="{items.length * rowHeight}px">
    {#each indices as index (itemKey(items[index] as T))}
      <div
        class="row"
        role="row"
        data-index={index}
        aria-rowindex={index + 1 + (header ? 1 : 0)}
        style:height="{rowHeight}px"
        style:transform="translateY({index * rowHeight}px)"
        style:grid-template-columns={columns}
      >
        {@render row(items[index] as T, index)}
      </div>
    {/each}
  </div>
</div>

<style>
  .scroller {
    height: 100%;
    overflow: auto;
    position: relative;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--panel);
    contain: strict;
    -webkit-overflow-scrolling: touch;
  }
  .head {
    position: sticky;
    top: 0;
    z-index: 2;
    display: grid;
    gap: 12px;
    align-items: center;
    padding: 0 12px;
    min-height: 40px;
    background: var(--panel-2);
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
    gap: 12px;
    align-items: center;
    padding: 0 12px;
    border-bottom: 1px solid var(--line);
    will-change: transform;
  }
</style>
