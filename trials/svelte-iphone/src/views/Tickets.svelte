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
    <VirtualList items={rows} rowHeight={ROW_HEIGHT} label="Tickets" scrollTo={atIndex >= 0 ? atIndex : null}>
      {#snippet header()}
        <div class="line">
          <span role="columnheader">Id</span>
          <span role="columnheader">Title</span>
          <span role="columnheader" class="hide-narrow">Owner</span>
        </div>
      {/snippet}
      {#snippet row(t)}
        <button
          type="button"
          class="line cell"
          aria-current={sel === t.id ? "true" : undefined}
          data-id={t.id}
          onclick={() => router.go({ sel: t.id }, true)}
        >
          <span role="cell" class="mono">{t.id}</span>
          <span role="cell" class="title">{t.title}</span>
          <span role="cell" class="hide-narrow">{t.owner}</span>
        </button>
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
  .line {
    display: grid;
    grid-template-columns: 72px 1fr auto;
    gap: 12px;
    align-items: center;
    padding: 0 12px;
    height: 100%;
    min-height: 40px;
  }
  .cell {
    width: 100%;
    border: 0;
    border-bottom: 1px solid var(--line);
    border-radius: 0;
    background: transparent;
    text-align: left;
    padding: 0 12px;
  }
  .cell[aria-current="true"] {
    background: var(--panel-2);
    box-shadow: inset 4px 0 0 var(--accent);
  }
  .mono {
    font-variant-numeric: tabular-nums;
    color: var(--muted);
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
    .line {
      grid-template-columns: 72px 1fr;
    }
  }
</style>
