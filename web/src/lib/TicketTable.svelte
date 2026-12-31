<script lang="ts">
  // The Tickets table (FT-668): the filtered tickets as sortable columns (ID,
  // kind icon, Title, Made by, Status, Priority, Area, Epic, Due, Updated). A heading
  // sorts by its column and pressed again turns the order round (aria-sort
  // says which); the header stays put while the rows scroll, and only the
  // table scrolls sideways. A row opens its ticket like a list row does.
  import BlockedMark from './BlockedMark.svelte';
  import { day } from './find';
  import KindIcon from './KindIcon.svelte';
  import type { IndexItem } from './localIndex.svelte';
  import { itemHref, openItem } from './router.svelte';
  import { TABLE_COLUMNS, type TableColumn, type TableSort } from './ticketLayouts';
  import { areaOf, dueOf, dueSoon, dueText, makerOf, statusGroup, statusWord } from './tickets';

  interface Props {
    rows: readonly IndexItem[];
    sort: TableSort;
    onsort: (c: TableColumn) => void;
    /** The epic's title for a parent id (the id when the copy has no title). */
    epicTitle: (id: string) => string;
    /** The ticket open beside the list, marked. */
    openId: string | null;
    /** Fill the height it is given (the split's list pane); otherwise it is held to most of the window. */
    fill?: boolean;
    /** Today (`2026-12-11`): a due date within three days, or past, is amber. */
    today?: string;
  }
  let { rows, sort, onsort, epicTitle, openId, fill = false, today = '' }: Props = $props();

  const updatedText = (ms: number | null) => dueText(day(ms) ?? '');
</script>

<div class="tscroll" class:fill data-ticket-table>
  <table aria-label="Tickets, table">
    <thead>
      <tr>
        {#each TABLE_COLUMNS as c (c.id)}
          <th
            scope="col"
            class="c-{c.id}"
            aria-sort={sort.column === c.id ? (sort.dir === 'asc' ? 'ascending' : 'descending') : 'none'}
            data-col={c.id}
          >
            <button type="button" onclick={() => onsort(c.id)}
              >{c.label}<span class="arrow" aria-hidden="true">{sort.column === c.id ? (sort.dir === 'asc' ? '▲' : '▼') : ''}</span></button
            >
          </th>
        {/each}
      </tr>
    </thead>
    <tbody>
      {#each rows as i (i.id)}
        {@const group = statusGroup(i.kind, i.status)}
        {@const due = dueOf(i)}
        <tr class:sel={openId === i.id}>
          <td class="c-id"
            ><a href={itemHref(i.id)} data-ticket={i.id} aria-current={openId === i.id ? 'true' : undefined} onclick={(e) => openItem(e, i.id)}>{i.id}</a></td
          >
          <td class="c-kind"><KindIcon kind={i.kind} /></td>
          <td class="c-title"><a href={itemHref(i.id)} tabindex="-1" onclick={(e) => openItem(e, i.id)}>{i.title || '(untitled)'}</a></td>
          <td class="c-by">{makerOf(i)}</td>
          <td class="c-status">{#if i.status}<span class="st g-{group ?? 'none'}">{statusWord(i.status)}</span>{/if} <BlockedMark by={i.blockedBy} other={i.otherBlockers} /></td>
          <td class="c-priority">{#if i.priority && i.priority !== 'none'}<span class="pr p-{i.priority}">{i.priority}</span>{/if}</td>
          <td class="c-area">{areaOf(i)}</td>
          <td class="c-epic">{i.parent ? epicTitle(i.parent) : ''}</td>
          <td class="c-due" class:soon={due !== null && group !== 'done' && group !== 'canceled' && dueSoon(due, today)} data-due={due ?? undefined}
            >{due ? dueText(due) : ''}</td
          >
          <td class="c-updated">{updatedText(i.updated)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
</div>

<style>
  /* the table is its own scroller both ways, so the header sticks and only the table scrolls sideways */
  .tscroll {
    overflow: auto;
    min-height: 0;
    max-height: 75dvh;
    border: 1px solid var(--line);
    border-radius: 10px;
  }

  .tscroll.fill {
    flex: 1;
    max-height: none;
  }

  table {
    width: 100%;
    min-width: 880px;
    border-collapse: separate;
    border-spacing: 0;
    font-size: var(--fs-xs);
  }

  th {
    position: sticky;
    top: 0;
    z-index: 1;
    background: var(--ink-2);
    border-bottom: 1px solid var(--line-strong);
    text-align: left;
    padding: 0;
    white-space: nowrap;
  }

  th button {
    display: flex;
    align-items: center;
    gap: 4px;
    width: 100%;
    min-height: 32px;
    padding: 0 8px;
    border: 0;
    background: transparent;
    color: var(--text-dim);
    font: 600 var(--fs-xs) var(--font-sans, inherit);
    text-align: left;
    cursor: pointer;
  }

  th button:hover,
  th[aria-sort='ascending'] button,
  th[aria-sort='descending'] button {
    color: var(--text);
  }

  .arrow {
    font-size: 0.6rem;
    color: var(--live);
  }

  td {
    padding: 5px 8px;
    border-bottom: 1px solid var(--line);
    color: var(--text-dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 14rem;
    vertical-align: middle;
  }

  tr:hover td {
    background: color-mix(in srgb, var(--text) 4%, transparent);
  }

  tr.sel td {
    background: var(--live-soft);
  }

  td a {
    color: var(--text);
    text-decoration: none;
  }

  .c-id a {
    font-family: var(--font-mono);
    color: var(--live);
  }

  td.c-title {
    max-width: 20rem;
  }

  /* the long-word columns give way, so Due stays on screen on a laptop */
  td.c-by,
  td.c-area {
    max-width: 8rem;
  }

  td.c-epic {
    max-width: 10rem;
  }

  .c-kind {
    width: 28px;
  }

  .c-due,
  .c-updated {
    font-family: var(--font-mono);
  }

  .c-due.soon {
    color: var(--needs);
  }

  .st {
    font: 500 var(--fs-xs) var(--font-mono);
    border: 1px solid;
    border-radius: 5px;
    padding: 0 6px;
  }

  .g-backlog,
  .g-none {
    color: var(--text-dim);
    border-color: var(--line-strong);
  }

  .g-todo {
    color: var(--todo);
    border-color: color-mix(in srgb, var(--todo) 40%, transparent);
  }

  .g-active {
    color: var(--doing);
    border-color: color-mix(in srgb, var(--doing) 45%, transparent);
  }

  .g-waiting {
    color: var(--needs);
    border-color: color-mix(in srgb, var(--needs) 45%, transparent);
  }

  .g-done,
  .g-canceled {
    color: var(--up);
    border-color: color-mix(in srgb, var(--up) 40%, transparent);
  }

  .pr {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }

  .pr::before {
    content: '';
    width: 6px;
    height: 6px;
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

  /* a touch screen or a phone: the heading buttons are finger targets */
  @media (max-width: 1099px), (pointer: coarse) {
    th button {
      min-height: 44px;
    }

    td {
      padding: 10px 8px;
    }
  }
</style>
