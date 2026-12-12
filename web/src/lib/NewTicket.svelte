<script lang="ts">
  // New ticket on a phone (FT-542, FT-659): the floating ＋ opens this bottom
  // sheet with the full form (lib/TicketForm.svelte, FT-670), the same one a
  // desktop shows in the Tickets screen's right pane. On success the new
  // ticket's page opens. A fresh form each time it opens.
  import Sheet from './Sheet.svelte';
  import TicketForm from './TicketForm.svelte';
  import { leaveQuestion } from './tickets';
  import type { IndexItem } from './localIndex.svelte';

  let {
    open,
    items,
    labels = new Map(),
    onclose,
    oncreated,
  }: {
    open: boolean;
    /** The rows on this device (categories and open epics come from them). */
    items: IndexItem[];
    /** The words for a category code (FT-655: labels, not codes); a code with none shows as itself. */
    labels?: ReadonlyMap<string, string>;
    onclose: () => void;
    oncreated: (id: string) => void;
  } = $props();

  let maybeMade = $state('');

  /** Closing the sheet asks only when a ticket may have been made and nobody knows yet (FT-693). */
  function close() {
    if (!maybeMade || confirm(leaveQuestion(maybeMade))) onclose();
  }
</script>

<Sheet {open} title="New ticket" onclose={close}>
  {#if open}<TicketForm {items} {labels} bind:maybeMade oncancel={onclose} {oncreated} />{/if}
</Sheet>
