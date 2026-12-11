<script lang="ts">
  // The calendar layout: one month as a grid (Monday first), each day with a
  // count and its first titles. Tapping a day (a real button, not a hover)
  // lists that day's items below the grid. At most 31 days are drawn, so the
  // layout is bounded by the month however many rows there are.
  //
  // Which day an item is on comes from `dateOf`: the view's date column
  // (today the index's last change; a due date the day the index carries one).
  // An item with no day is not on the calendar, and the page says how many.
  import { tick } from 'svelte';
  import type { IndexItem } from './localIndex.svelte';
  import { addDays, byDay, monthGrid, monthOf, shiftMonth } from './viewsLayouts';

  interface Props {
    rows: readonly IndexItem[];
    dateOf: (item: IndexItem) => string | null;
    /** What the dates are, as words after "by": "last change". */
    by: string;
    /** The month shown, `YYYY-MM`. */
    month: string;
    /** Today, `YYYY-MM-DD`. */
    today: string;
    onmonth: (month: string) => void;
    href: (id: string) => string;
    label: string;
  }
  let { rows, dateOf, by, month, today, onmonth, href, label }: Props = $props();

  const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  const WEEK = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
  /** Titles shown in a day's cell; the day list below has them all. */
  const SHOWN = 2;
  /** Items listed for a day until asked for more. */
  const CAP = 100;

  let selected = $state<string | null>(null);
  let cursor = $state<string | null>(null);
  let all = $state(false);

  const days = $derived(byDay(rows, dateOf));
  const undated = $derived(rows.reduce((n, r) => n + (dateOf(r) === null ? 1 : 0), 0));
  const grid = $derived(monthGrid(month));
  const title = $derived(`${MONTHS[Number(month.slice(5, 7)) - 1] ?? ''} ${month.slice(0, 4)}`);
  const inMonth = $derived(grid.flat().reduce((n, d) => n + (d ? (days.get(d)?.length ?? 0) : 0), 0));
  const first = $derived(`${month}-01`);
  /** The one day in the grid that Tab reaches; the arrow keys move from it. */
  const tabDay = $derived(
    cursor && monthOf(cursor) === month ? cursor : selected && monthOf(selected) === month ? selected : monthOf(today) === month ? today : first,
  );
  const chosen = $derived(selected ? (days.get(selected) ?? []) : []);

  const words = (d: string) => `${Number(d.slice(8, 10))} ${MONTHS[Number(d.slice(5, 7)) - 1] ?? ''} ${d.slice(0, 4)}`;
  const count = (n: number) => `${n} ${n === 1 ? 'item' : 'items'}`;

  function go(m: string) {
    selected = null;
    cursor = null;
    all = false;
    onmonth(m);
  }

  function pick(d: string) {
    selected = d;
    cursor = d;
    all = false;
  }

  function showToday() {
    onmonth(monthOf(today));
    selected = today;
    cursor = today;
    all = false;
  }

  async function onKey(e: KeyboardEvent) {
    const step = ({ ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 } as Record<string, number | undefined>)[e.key];
    if (step === undefined) return;
    const from = (e.target as HTMLElement).closest<HTMLElement>('[data-day]')?.dataset.day;
    if (!from) return;
    e.preventDefault();
    const to = addDays(from, step);
    cursor = to;
    if (monthOf(to) !== month) onmonth(monthOf(to));
    await tick();
    document.querySelector<HTMLElement>(`[data-calendar] button[data-day="${to}"]`)?.focus();
  }
</script>

<div class="cal" data-calendar>
  <div class="bar">
    <button class="btn" type="button" onclick={() => go(shiftMonth(month, -1))} aria-label="Previous month" data-cal="prev">Previous</button>
    <h2 class="month" data-cal-month={month}>{title}</h2>
    <button class="btn" type="button" onclick={showToday} data-cal="today">Today</button>
    <button class="btn" type="button" onclick={() => go(shiftMonth(month, 1))} aria-label="Next month" data-cal="next">Next</button>
  </div>
  <p class="note" role="status" data-cal-note>
    Days are by {by}.
    {inMonth === 0 ? `Nothing in ${title}.` : `${count(inMonth)} in ${title}.`}
    {#if undated > 0}{count(undated)} with no date {undated === 1 ? 'is' : 'are'} not on the calendar.{/if}
  </p>

  <!-- the arrow keys move between days (a convenience on top of Tab); every day is also a button -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <table aria-label={label} onkeydown={onKey}>
    <thead>
      <tr>
        {#each WEEK as w (w)}
          <th scope="col"><abbr title={w}>{w.slice(0, 3)}</abbr></th>
        {/each}
      </tr>
    </thead>
    <tbody>
      {#each grid as week, wi (wi)}
        <tr>
          {#each week as d, di (di)}
            {#if d}
              {@const here = days.get(d) ?? []}
              <td>
                <button
                  class="day"
                  class:today={d === today}
                  type="button"
                  data-day={d}
                  data-count={here.length}
                  aria-pressed={d === selected}
                  aria-label={`${words(d)}, ${count(here.length)}${d === today ? ', today' : ''}`}
                  tabindex={d === tabDay ? 0 : -1}
                  onclick={() => pick(d)}
                >
                  <span class="num">{Number(d.slice(8, 10))}</span>
                  {#if here.length > 0}
                    <span class="n" aria-hidden="true">{here.length}</span>
                    <span class="titles" aria-hidden="true">
                      {#each here.slice(0, SHOWN) as i (i.id)}<span class="t">{i.title || '(untitled)'}</span>{/each}
                      {#if here.length > SHOWN}<span class="t more">+{here.length - SHOWN} more</span>{/if}
                    </span>
                  {/if}
                </button>
              </td>
            {:else}
              <td class="blank"></td>
            {/if}
          {/each}
        </tr>
      {/each}
    </tbody>
  </table>

  <section class="list" aria-label={selected ? `Items on ${words(selected)}` : 'Items on the chosen day'} data-day-list={selected ?? ''}>
    {#if !selected}
      <p class="note">Tap a day to list its items.</p>
    {:else}
      <h3>{words(selected)} <span class="count">{count(chosen.length)}</span></h3>
      {#if chosen.length === 0}
        <p class="note">Nothing in this view is on this day.</p>
      {:else}
        <ul>
          {#each all ? chosen : chosen.slice(0, CAP) as i (i.id)}
            <li>
              <a class="entry" href={href(i.id)} data-entry={i.id}>
                <span class="etitle">{i.title || '(untitled)'}</span>
                <span class="emeta">{[i.id, i.kind, i.status].filter(Boolean).join(' · ')}</span>
              </a>
            </li>
          {/each}
        </ul>
        {#if !all && chosen.length > CAP}
          <div><button class="btn" type="button" onclick={() => (all = true)}>Show all {chosen.length}</button></div>
        {/if}
      {/if}
    {/if}
  </section>
</div>

<style>
  .cal {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }

  .month {
    flex: 1 1 auto;
    margin: 0;
    text-align: center;
    font-size: var(--fs-l);
  }

  .note {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  table {
    width: 100%;
    table-layout: fixed;
    border-collapse: separate;
    border-spacing: 2px;
  }

  th {
    font-size: var(--fs-s);
    font-weight: 600;
    color: var(--text-dim);
    padding: var(--sp-1) 0;
  }

  abbr {
    text-decoration: none;
  }

  td {
    padding: 0;
    vertical-align: top;
  }

  .blank {
    background: transparent;
  }

  .day {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    width: 100%;
    min-height: 56px;
    padding: var(--sp-1);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    color: var(--text);
    font: inherit;
    font-size: var(--fs-s);
    text-align: left;
    overflow: hidden;
  }

  .day[aria-pressed='true'] {
    border-color: var(--live);
    background: var(--live-soft);
  }

  .day.today .num {
    color: var(--live);
    font-weight: 700;
  }

  .n {
    padding: 0 var(--sp-2);
    border-radius: 999px;
    border: 1px solid var(--line-strong);
    line-height: 1.4;
  }

  .titles {
    display: none;
    flex-direction: column;
    gap: 1px;
    width: 100%;
    min-width: 0;
    color: var(--text-dim);
  }

  .t {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* a phone has no room for titles: the count shows, the tap lists them */
  @media (min-width: 640px) {
    .day {
      min-height: 96px;
    }

    .titles {
      display: flex;
    }
  }

  .list h3 {
    margin: 0 0 var(--sp-2);
    font-size: var(--fs-m);
  }

  .count {
    margin-left: var(--sp-2);
    font-size: var(--fs-s);
    font-weight: 400;
    color: var(--text-dim);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  li + li {
    border-top: 1px solid var(--line);
  }

  .entry {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    min-height: 56px;
    padding: 0 var(--sp-3);
    color: var(--text);
  }

  .etitle,
  .emeta {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .emeta {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
