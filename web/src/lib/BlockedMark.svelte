<script lang="ts">
  // The Blocked mark (FT-691): the ticket has an open ticket that blocks it.
  // It stands beside the ticket's own status and never replaces it; the server
  // works it out from the open "blocks" links (crates/flynnosd/src/portal_find.rs).
  import { blockedText } from './tickets';

  let { by, other }: { /** The open blockers' ids. */ by: readonly string[]; /** Blockers that are not named. */ other: number } = $props();

  const text = $derived(blockedText(by, other));
</script>

{#if text}<span class="blk" data-blocked title={text}>Blocked<span class="sr-only">{text.slice('Blocked'.length)}</span></span>{/if}

<style>
  .blk {
    /* positioned, so the hidden words stay inside it instead of widening a scroller */
    position: relative;
    flex: none;
    font: 600 var(--fs-xs) var(--font-mono);
    color: var(--down);
    border: 1px solid color-mix(in srgb, var(--down) 55%, transparent);
    border-radius: 5px;
    padding: 0 6px;
    white-space: nowrap;
  }
</style>
