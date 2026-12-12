<script lang="ts">
  // The Tickets timeline (FT-668): the filtered tickets by date on a simple
  // axis of weeks, oldest first, with a "Today" line in the current week.
  // A ticket is placed by its due day (or a planned or start day when the row
  // carries one); "By last change" places every ticket by when it last
  // changed instead. Tickets with no date are listed under "No date".
  import BlockedMark from './BlockedMark.svelte';
  import KindIcon from './KindIcon.svelte';
  import type { IndexItem } from './localIndex.svelte';
  import { itemHref, openItem } from './router.svelte';
  import { ticketDate, timelineWeeks } from './ticketLayouts';
  import { isBlocked, statusGroup, statusWord } from './tickets';

  interface Props {
    rows: readonly IndexItem[];
    /** Today, `2026-12-11` (UTC). */
    today: string;
    /** What the tickets are placed by. */
    by: 'due' | 'updated';
    onby: (by: 'due' | 'updated') => void;
    openId: string | null;
  }
  let { rows, today, by, onby, openId }: Props = $props();

  const dateOf = $derived(by === 'due' ? ticketDate : (i: IndexItem) => (i.updated === null ? null : new Date(i.updated).toISOString().slice(0, 10)));
  const placed = $derived(timelineWeeks(rows, today, dateOf));
  const dated = $derived(rows.length - placed.undated.length);

  const DAY = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' });
  const WEEKDAY = new Intl.DateTimeFormat('en-US', { weekday: 'short', timeZone: 'UTC' });
  const at = (d: string) => Date.UTC(Number(d.slice(0, 4)), Number(d.slice(5, 7)) - 1, Number(d.slice(8, 10)));
  const dayText = (d: string) => DAY.format(at(d));
  const weekText = (start: string) => {
    const end = new Date(at(start) + 6 * 86_400_000).toISOString().slice(0, 10);
    return `${dayText(start)} – ${dayText(end)}`;
  };
  const isNow = (start: string) => today >= start && today <= new Date(at(start) + 6 * 86_400_000).toISOString().slice(0, 10);
</script>

<div class="tl" data-ticket-timeline>
  <div class="tlhead">
    <div class="seg" role="radiogroup" aria-label="Place tickets by">
      <button type="button" role="radio" aria-checked={by === 'due'} onclick={() => onby('due')}>Due date</button>
      <button type="button" role="radio" aria-checked={by === 'updated'} onclick={() => onby('updated')}>Last change</button>
    </div>
    <span class="note" data-timeline-note>{dated} of {rows.length} {by === 'due' ? 'with a date' : 'placed'}</span>
  </div>

  {#if placed.weeks.length === 0}
    <div class="empty" data-timeline-empty>
      <p class="et">No dates to place</p>
      <p class="ew">
        {by === 'due'
          ? 'None of these tickets has a due, planned or start date on this device. They are listed under No date; pick Last change to place them by when they last changed.'
          : 'None of these tickets has a last change on this device.'}
      </p>
    </div>
  {:else}
    <ol class="axis" aria-label="Weeks">
      {#each placed.weeks as w (w.start)}
        {@const now = isNow(w.start)}
        <li class="week" class:now data-week={w.start}>
          <h3 class="wh"><span>Week of {weekText(w.start)}</span><span class="n">{w.rows.length}</span></h3>
          <ul class="items">
            {#each w.rows as r, k (r.item.id)}
              {#if now && r.day > today && (k === 0 || w.rows[k - 1]!.day <= today)}
                <li class="today" data-today aria-label={`Today, ${dayText(today)}`}><span>Today · {dayText(today)}</span></li>
              {/if}
              {@render entry(r.item, r.day)}
            {/each}
            {#if now && (w.rows.length === 0 || w.rows[w.rows.length - 1]!.day <= today)}
              <li class="today" data-today aria-label={`Today, ${dayText(today)}`}><span>Today · {dayText(today)}</span></li>
            {/if}
          </ul>
        </li>
      {/each}
    </ol>
  {/if}

  {#if placed.undated.length > 0}
    <section class="nodate" aria-label={`No date, ${placed.undated.length}`} data-timeline-nodate>
      <h3 class="wh"><span>No date</span><span class="n">{placed.undated.length}</span></h3>
      <ul class="items">
        {#each placed.undated as i (i.id)}{@render entry(i, null)}{/each}
      </ul>
    </section>
  {/if}
</div>

{#snippet entry(i: IndexItem, day: string | null)}
  {@const g = statusGroup(i.kind, i.status)}
  <li class="it" class:sel={openId === i.id} class:past={day !== null && by === 'due' && day < today && g !== 'done' && g !== 'canceled'}>
    <span class="d">{day ? `${WEEKDAY.format(at(day))} ${dayText(day)}` : ''}</span>
    <a href={itemHref(i.id)} data-ticket={i.id} aria-current={openId === i.id ? 'true' : undefined} onclick={(e) => openItem(e, i.id)}>
      <span class="id">{i.id}</span>
      <KindIcon kind={i.kind} size={14} />
      <span class="t">{i.title || '(untitled)'}</span>
    </a>
    <span class="sts" class:blocked={isBlocked(i)}>
      {#if i.status}<span class="st g-{g ?? 'none'}">{statusWord(i.status)}</span>{/if}
      <BlockedMark by={i.blockedBy} other={i.otherBlockers} />
    </span>
  </li>
{/snippet}

<style>
  .tl {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .tlhead {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .seg {
    display: inline-flex;
    border: 1px solid var(--line);
    border-radius: 7px;
    overflow: hidden;
  }

  .seg button {
    min-height: 28px;
    padding: 0 10px;
    border: 0;
    background: transparent;
    color: var(--text-dim);
    font-size: var(--fs-xs);
    cursor: pointer;
  }

  .seg button[aria-checked='true'] {
    background: var(--live-soft);
    color: var(--live);
  }

  .note {
    font: var(--fs-xs) var(--font-mono);
    color: var(--text-faint);
  }

  .empty {
    padding: var(--sp-4);
    border: 1px dashed var(--line-strong);
    border-radius: 10px;
  }

  .et {
    margin: 0 0 4px;
    font-weight: 600;
  }

  .ew {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .axis {
    list-style: none;
    margin: 0;
    padding: 0 0 0 14px;
    border-left: 2px solid var(--line-strong);
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .week {
    position: relative;
  }

  /* a tick on the axis for each week */
  .week::before {
    content: '';
    position: absolute;
    left: -20px;
    top: 7px;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--ink-1, var(--ink-2));
    border: 2px solid var(--line-strong);
  }

  .week.now::before {
    border-color: var(--live);
    background: var(--live);
  }

  .wh {
    margin: 0 0 4px;
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text-dim);
  }

  .now .wh {
    color: var(--live);
  }

  .n {
    font: 400 var(--fs-xs) var(--font-mono);
    color: var(--text-faint);
  }

  .items {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--line);
    border-radius: 8px;
    overflow: hidden;
  }

  .items:empty {
    display: none;
  }

  .it {
    display: grid;
    grid-template-columns: 5.5rem minmax(0, 1fr) auto;
    align-items: center;
    gap: 8px;
    padding: 5px 10px;
    border-top: 1px solid var(--line);
    font-size: var(--fs-xs);
  }

  .it:first-child {
    border-top: 0;
  }

  .it.sel {
    background: var(--live-soft);
  }

  .d {
    font-family: var(--font-mono);
    color: var(--text-dim);
  }

  .past .d {
    color: var(--down);
  }

  .it a {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    color: var(--text);
    text-decoration: none;
  }

  .id {
    flex: none;
    font-family: var(--font-mono);
    color: var(--live);
  }

  .t {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-s);
  }

  .today {
    position: relative;
    padding: 2px 10px;
    border-top: 2px solid var(--needs);
    font: 600 var(--fs-xs) var(--font-mono);
    color: var(--needs);
  }

  .nodate .items {
    border-style: dashed;
  }

  .nodate .it {
    grid-template-columns: minmax(0, 1fr) auto;
  }

  .nodate .d {
    display: none;
  }

  .sts {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .st {
    font: 500 var(--fs-xs) var(--font-mono);
    border: 1px solid;
    border-radius: 5px;
    padding: 0 6px;
    white-space: nowrap;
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

  @media (max-width: 1099px), (pointer: coarse) {
    .seg button {
      min-height: 44px;
    }

    .it {
      grid-template-columns: 4.5rem minmax(0, 1fr);
      padding: 8px 10px;
    }

    .it a {
      min-height: 44px;
    }

    /* no room for the status here, unless the ticket is blocked: then both go under the title */
    .it .sts {
      display: none;
    }

    .it .sts.blocked {
      display: flex;
      grid-column: 2;
    }

    .nodate .it .sts.blocked {
      grid-column: 1;
    }

    .nodate .it {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
