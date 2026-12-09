<script lang="ts" generics="T">
  import type { Snippet } from "svelte";

  type Props = {
    items: readonly T[];
    rowHeight: number;
    label: string;
    overscan?: number;
    header?: Snippet;
    row: Snippet<[T, number]>;
    /** Row index to scroll to; changing it scrolls. */
    scrollTo?: number | null;
  };
  let { items, rowHeight, label, overscan = 8, header, row, scrollTo = null }: Props = $props();

  let scroller = $state<HTMLDivElement>();
  let scrollTop = $state(0);
  let viewport = $state(600);

  const first = $derived(Math.max(0, Math.floor(scrollTop / rowHeight) - overscan));
  const last = $derived(Math.min(items.length, Math.ceil((scrollTop + viewport) / rowHeight) + overscan));
  const visible = $derived(items.slice(first, last));

  // Jumping to a row is an external command, so an effect is the right tool here
  // (it does not compute a value, it drives the DOM).
  $effect(() => {
    if (scrollTo !== null && scroller) scroller.scrollTop = scrollTo * rowHeight;
  });
</script>

<!-- A scrollable region must be keyboard-reachable (WCAG 2.1.1), so it takes tabindex. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
  class="scroller"
  bind:this={scroller}
  bind:clientHeight={viewport}
  onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}
  role="table"
  aria-label={label}
  aria-rowcount={items.length + (header ? 1 : 0)}
  tabindex="0"
  data-testid="virtual-scroller"
>
  {#if header}
    <div class="head" role="row" aria-rowindex={1}>{@render header()}</div>
  {/if}
  <div class="space" style:height="{items.length * rowHeight}px">
    {#each visible as item, i (first + i)}
      {@const index = first + i}
      <div
        class="row"
        role="row"
        aria-rowindex={index + 1 + (header ? 1 : 0)}
        style:height="{rowHeight}px"
        style:transform="translateY({index * rowHeight}px)"
      >
        {@render row(item, index)}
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
    will-change: transform;
  }
</style>
