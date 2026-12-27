<script lang="ts">
  // The board layout: one column per value of the kind's status list (from
  // the registry, never written here), a card per item. A card moves by drag
  // on a desktop or by its "Move to" list (a keyboard and a thumb both reach
  // it). A move is not made here: the screen's `onmove` plans and applies it
  // through the command route, and the card sits where the index says it is
  // until the index changes.
  import type { IndexItem } from './localIndex.svelte';

  interface Props {
    /** The status values, in the registry's order. */
    columns: string[];
    rows: readonly IndexItem[];
    href: (id: string) => string;
    /** Ask for a move; resolves when it is done or refused. */
    onmove: (item: IndexItem, status: string) => void | Promise<void>;
    /** Ids whose move is in flight. */
    moving: ReadonlySet<string>;
    label: string;
  }
  let { columns, rows, href, onmove, moving, label }: Props = $props();

  /** The most cards drawn in one column until asked for more. */
  const CAP = 100;
  let open = $state<Record<string, boolean>>({});
  let overCol = $state<string | null>(null);

  // an item whose status is not in the list (or has none) is shown, not hidden
  const known = $derived(new Set(columns));
  const other = $derived(rows.filter((r) => !r.status || !known.has(r.status)));
  const lanes = $derived([
    ...columns.map((c) => ({ name: c, title: c, rows: rows.filter((r) => r.status === c) })),
    ...(other.length > 0 ? [{ name: '', title: 'No status', rows: other }] : []),
  ]);

  function dragStart(e: DragEvent, item: IndexItem) {
    e.dataTransfer?.setData('text/plain', item.id);
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
  }

  function drop(e: DragEvent, lane: string) {
    e.preventDefault();
    overCol = null;
    const id = e.dataTransfer?.getData('text/plain');
    const item = rows.find((r) => r.id === id);
    if (item && lane !== '' && item.status !== lane) void onmove(item, lane);
  }
</script>

<div class="board" role="group" aria-label={label} data-board>
  {#each lanes as lane (lane.name)}
    <!-- the lane is only a drop target for a pointer; the same move is on every card's list, so a keyboard or a thumb never needs the drop -->
    <section
      class="lane"
      class:over={overCol === lane.name}
      aria-label={`${lane.title}, ${lane.rows.length}`}
      data-lane={lane.name}
      ondragover={(e) => {
        if (lane.name !== '') {
          e.preventDefault();
          overCol = lane.name;
        }
      }}
      ondragleave={() => (overCol = null)}
      ondrop={(e) => drop(e, lane.name)}
    >
      <h3>{lane.title} <span class="count">{lane.rows.length}</span></h3>
      <ul>
        {#each open[lane.name] ? lane.rows : lane.rows.slice(0, CAP) as item (item.id)}
          <li class="card" class:busy={moving.has(item.id)} draggable="true" ondragstart={(e) => dragStart(e, item)} data-card={item.id}>
            <a class="ctitle" href={href(item.id)}>{item.title || '(untitled)'}</a>
            <span class="cid">{item.id}</span>
            <div class="move">
              <select
                aria-label={`Move ${item.id} to`}
                value={item.status ?? ''}
                disabled={moving.has(item.id)}
                onchange={(e) => {
                  const v = e.currentTarget.value;
                  // the list shows where the card is until the index says it moved (a move may be cancelled)
                  e.currentTarget.value = item.status ?? '';
                  if (v !== '' && v !== item.status) void onmove(item, v);
                }}
              >
                {#if !item.status || !known.has(item.status)}<option value="">{item.status ?? 'No status'}</option>{/if}
                {#each columns as c (c)}
                  <option value={c}>{c}</option>
                {/each}
              </select>
            </div>
          </li>
        {/each}
      </ul>
      {#if !open[lane.name] && lane.rows.length > CAP}
        <button class="btn" type="button" onclick={() => (open[lane.name] = true)}>Show all {lane.rows.length}</button>
      {/if}
    </section>
  {/each}
</div>

<style>
  .board {
    display: flex;
    gap: var(--sp-3);
    overflow-x: auto;
    align-items: flex-start;
    height: min(68dvh, 720px);
    min-height: 280px;
    padding-bottom: var(--sp-2);
  }

  .lane {
    flex: 0 0 15rem;
    max-height: 100%;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  .lane.over {
    border-color: var(--live);
    background: var(--live-soft);
  }

  h3 {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
    display: flex;
    justify-content: space-between;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-3);
    cursor: grab;
  }

  .card.busy {
    opacity: 0.55;
  }

  .ctitle {
    display: flex;
    align-items: center;
    min-height: 44px;
    color: var(--text);
  }

  .cid {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .move select {
    width: 100%;
    min-height: 44px;
    font-size: 16px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    color: var(--text);
  }
</style>
