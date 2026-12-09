<script lang="ts">
  import { TICKETS } from "../lib/data";
  import VirtualList from "../lib/VirtualList.svelte";
  import { router } from "../lib/router.svelte";

  // Filter and selection live in the URL (q, sel), so the palette and Back can drive them.
  const q = $derived(router.param("q") ?? "");
  const sel = $derived(router.param("sel"));

  const rows = $derived.by(() => {
    const needle = q.trim().toLowerCase();
    if (!needle) return TICKETS;
    return TICKETS.filter((t) => t.id.toLowerCase().includes(needle) || t.title.toLowerCase().includes(needle));
  });

  // `at` is set by the command palette to scroll to a ticket; a click only selects.
  const at = $derived(router.param("at"));
  const atIndex = $derived(at ? rows.findIndex((t) => t.id === at) : -1);
  const ROW_HEIGHT = 48;
</script>

<section>
  <h2>Tickets <span class="count" data-testid="ticket-count">{rows.length.toLocaleString("en")} rows</span></h2>
  <label class="filter">
    <span class="visually-hidden">Filter tickets</span>
    <input
      type="search"
      placeholder="Filter by id or title"
      value={q}
      oninput={(e) => router.go({ q: e.currentTarget.value }, true)}
    />
  </label>
  <div class="table">
    <VirtualList
      items={rows}
      rowHeight={ROW_HEIGHT}
      label="Tickets"
      itemKey={(t) => t.id}
      scrollTo={atIndex >= 0 ? atIndex : null}
      onscrolled={() => router.go({ at: null }, true)}
    >
      {#snippet header()}
        <span role="columnheader">Id</span>
        <span role="columnheader">Title</span>
        <span role="columnheader" class="hide-narrow">Owner</span>
      {/snippet}
      {#snippet row(t)}
        <span role="cell" class="mono">
          <!-- The button sits inside the id cell; its ::after stretches over the whole row. -->
          <button
            type="button"
            class="pick"
            aria-current={sel === t.id ? "true" : undefined}
            onclick={() => router.go({ sel: t.id }, true)}>{t.id}</button
          >
        </span>
        <span role="cell" class="title">{t.title}</span>
        <span role="cell" class="hide-narrow">{t.owner}</span>
      {/snippet}
    </VirtualList>
  </div>
</section>

<style>
  section {
    height: 100%;
    display: grid;
    grid-template-rows: auto auto 1fr;
    gap: 10px;
    min-height: 0;
  }
  .count {
    color: var(--muted);
    font-size: 0.85rem;
    font-weight: 400;
  }
  .filter input {
    width: 100%;
  }
  .table {
    min-height: 0;
  }
  .pick {
    min-height: 0;
    height: 100%;
    padding: 0;
    border: 0;
    background: transparent;
    font: inherit;
    color: inherit;
    text-align: left;
    font-variant-numeric: tabular-nums;
  }
  .pick::after {
    content: "";
    position: absolute;
    inset: 0;
  }
  .pick[aria-current="true"]::before {
    content: "";
    position: absolute;
    inset: 0 auto 0 0;
    width: 4px;
    background: var(--accent);
  }
  .mono {
    color: var(--muted);
    min-width: 0;
  }
  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  @media (max-width: 520px) {
    .hide-narrow {
      display: none;
    }
  }
</style>
