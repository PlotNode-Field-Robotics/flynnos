<script lang="ts">
  // The Tickets board (FT-668): one column per status group (Backlog, To do,
  // Active, Waiting, and Done when the Status filter lets done tickets in), a
  // small card per ticket (id, kind icon, title, priority dot, and Blocked when
  // an open ticket blocks it, FT-691). The columns
  // grow with their cards and scroll with the page (no fixed-height boxes);
  // when they do not fit side by side, the board scrolls sideways.
  //
  // A card moves to another column by dragging it, or by its "Move to" list
  // (keyboard and thumb). The screen's `onmove` plans and applies the status
  // change through the command route; the status is the kind's own first
  // status in that group, and a kind with none there is refused, not guessed.
  import BlockedMark from './BlockedMark.svelte';
  import KindIcon from './KindIcon.svelte';
  import type { IndexItem } from './localIndex.svelte';
  import { itemHref, openItem } from './router.svelte';
  import { codeWord } from './ticketEdit';
  import { statusFor } from './ticketLayouts';
  import { STATUS_GROUP_WORDS, isBlocked, statusGroup, type StatusGroup } from './tickets';

  interface Props {
    columns: StatusGroup[];
    rows: readonly IndexItem[];
    /** Ask for a move to a group; resolves when it is done or refused. */
    onmove: (item: IndexItem, group: StatusGroup) => void | Promise<void>;
    /** Ids whose move is in flight. */
    moving: ReadonlySet<string>;
    openId: string | null;
  }
  let { columns, rows, onmove, moving, openId }: Props = $props();

  let over = $state<string | null>(null);
  const word = (g: StatusGroup) => STATUS_GROUP_WORDS.find(([x]) => x === g)?.[1] ?? g;

  const lanes = $derived.by(() => {
    const out = columns.map((g) => ({ key: g as string, title: word(g), group: g as StatusGroup | null, rows: [] as IndexItem[] }));
    const other: IndexItem[] = [];
    for (const r of rows) {
      const g = statusGroup(r.kind, r.status);
      const lane = out.find((l) => l.group === g);
      if (lane) lane.rows.push(r);
      else other.push(r);
    }
    // a ticket whose status this page cannot place is shown, not hidden
    if (other.length > 0) out.push({ key: 'other', title: 'Other', group: null, rows: other });
    return out;
  });

  function dragStart(e: DragEvent, item: IndexItem) {
    e.dataTransfer?.setData('text/plain', item.id);
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
  }

  function drop(e: DragEvent, group: StatusGroup | null) {
    e.preventDefault();
    over = null;
    const id = e.dataTransfer?.getData('text/plain');
    const item = rows.find((r) => r.id === id);
    if (item && group && statusGroup(item.kind, item.status) !== group) void onmove(item, group);
  }
</script>

<div class="board" role="group" aria-label="Tickets, board" data-ticket-board>
  {#each lanes as lane (lane.key)}
    <!-- a drop target for a pointer only; every card has the same move in its list -->
    <section
      class="col g-{lane.key}"
      class:over={over === lane.key}
      aria-label={`${lane.title}, ${lane.rows.length}`}
      data-board-col={lane.key}
      ondragover={(e) => {
        if (lane.group) {
          e.preventDefault();
          over = lane.key;
        }
      }}
      ondragleave={() => (over = null)}
      ondrop={(e) => drop(e, lane.group)}
    >
      <h3><span>{lane.title}</span> <span class="n">{lane.rows.length}</span></h3>
      {#each lane.rows as i (i.id)}
        {@const g = statusGroup(i.kind, i.status)}
        <article class="card" class:busy={moving.has(i.id)} class:sel={openId === i.id} draggable="true" ondragstart={(e) => dragStart(e, i)} data-card={i.id}>
          <div class="top">
            <a class="cid" href={itemHref(i.id)} data-ticket={i.id} onclick={(e) => openItem(e, i.id)}>{i.id}</a>
            <KindIcon kind={i.kind} size={14} />
            {#if i.priority && i.priority !== 'none'}<span class="dot p-{i.priority}" title={`Priority ${i.priority}`}
                ><span class="sr">Priority {i.priority}</span></span
              >{/if}
            <select
              class="mv"
              aria-label={`Move ${i.id} to`}
              value={g ?? ''}
              disabled={moving.has(i.id)}
              onchange={(e) => {
                const v = e.currentTarget.value as StatusGroup;
                e.currentTarget.value = g ?? '';
                if (v && v !== g) void onmove(i, v);
              }}
            >
              {#if !g}<option value="">{i.status ? codeWord(i.status) : 'No status'}</option>{/if}
              {#each STATUS_GROUP_WORDS as [v, text] (v)}
                <option value={v} disabled={v !== g && statusFor(i.kind, v) === null}>{text}</option>
              {/each}
            </select>
          </div>
          <a class="ct" href={itemHref(i.id)} tabindex="-1" onclick={(e) => openItem(e, i.id)}>{i.title || '(untitled)'}</a>
          {#if isBlocked(i)}<div class="flag"><BlockedMark by={i.blockedBy} other={i.otherBlockers} /></div>{/if}
        </article>
      {/each}
      {#if lane.rows.length === 0}<p class="none">None</p>{/if}
    </section>
  {/each}
</div>

<style>
  .board {
    /* positioned, so the hidden priority words (absolute) stay inside its scroller instead of widening the page */
    position: relative;
    display: flex;
    gap: 10px;
    align-items: flex-start;
    overflow-x: auto;
    /* its width never comes from its columns: a phone page must not widen (and zoom out) to fit them */
    max-width: 100%;
    min-width: 0;
    contain: inline-size;
    padding-bottom: var(--sp-2);
  }

  .col {
    flex: 1 0 13.5rem;
    min-width: 13.5rem;
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: color-mix(in srgb, var(--ink-2) 92%, transparent);
  }

  .col.over {
    border-color: var(--live);
    background: var(--live-soft);
  }

  h3 {
    margin: 0 0 2px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-dim);
  }

  .g-todo h3 {
    color: var(--todo);
  }

  .g-active h3 {
    color: var(--doing);
  }

  .g-waiting h3 {
    color: var(--needs);
  }

  .g-done h3,
  .g-canceled h3 {
    color: var(--up);
  }

  .n {
    font: 400 var(--fs-xs) var(--font-mono);
    color: var(--text-faint);
  }

  .card {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 7px 9px;
    border: 1px solid var(--line-strong);
    border-radius: 8px;
    background: var(--ink-3);
    cursor: grab;
  }

  .card.busy {
    opacity: 0.55;
  }

  .card.sel {
    border-color: var(--live);
  }

  .top {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-dim);
  }

  .cid {
    font: var(--fs-xs) var(--font-mono);
    color: var(--live);
    text-decoration: none;
  }

  .ct {
    color: var(--text);
    font-size: var(--fs-s);
    line-height: 1.3;
    text-decoration: none;
    overflow-wrap: anywhere;
  }

  .flag {
    display: flex;
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: currentColor;
  }

  .p-urgent {
    color: var(--down);
  }

  .p-high {
    color: var(--needs);
  }

  .p-normal {
    color: var(--text-dim);
  }

  .p-low {
    color: var(--text-faint);
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  /* the move list: small, at the card's right */
  .mv {
    margin-left: auto;
    max-width: 6.5rem;
    height: 22px;
    min-height: 0;
    padding: 0 4px;
    border: 1px solid var(--line);
    border-radius: 5px;
    background: var(--ink-2);
    color: var(--text-dim);
    font-size: var(--fs-xs);
  }

  .none {
    margin: 0;
    padding: 4px 2px;
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }

  /* a phone: columns a thumb's width, side by side, the board scrolls sideways */
  @media (max-width: 1099px), (pointer: coarse) {
    .board {
      scroll-snap-type: x proximity;
    }

    .col {
      flex: 0 0 min(20rem, 82%);
      max-width: 20rem;
      scroll-snap-align: start;
    }

    .mv {
      height: 44px;
      font-size: 16px;
    }

    .cid,
    .ct {
      min-height: 44px;
      display: flex;
      align-items: center;
    }
  }
</style>
