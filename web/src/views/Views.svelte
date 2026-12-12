<script lang="ts">
  // Views: the items of one kind, as a list or a table, drawn from the
  // registry (GET /api/v1/registry) and the item index kept on this device.
  // The registry says which kinds exist, which views each has (layout,
  // columns, sort, filters) and where an item's page is; nothing here names a
  // kind. Rows are rows of the local index, so a row holds only the id, kind,
  // title, status, tags and last change, and the screen still works offline.
  // The choices live in the URL (kind, view, sort, filters, text, smart
  // filter) so a link or a reload comes back to the same place.
  //
  // Beyond the list and the table: a calendar, a gallery and a timeline (layouts
  // a view names; the pure parts are in viewsLayouts.ts), and (Portal stage 5,
  // Sea views) a board
  // (columns by status, from the registry), smart filters (named `find`
  // questions the server runs), saved views (on this device), and bulk edit
  // (pick rows, preview the server's plan, apply as one change with undo).
  //
  // Tickets (Portal stage 2B, FT-542): `?kind=task` with no layout or smart
  // filter chosen is the plain Tickets list: a search box, status (open by
  // default), priority and category filters, a "Hide FlynnOS" tick box (kept
  // on this device), tickets grouped under their parent project, and a New
  // ticket form. The layouts, smart filters and saved views above sit behind
  // its More button; picking a layout there opens the full Views screen for
  // tickets, with a button back. Other kinds (Codex) are unchanged.
  import { onMount } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import Board from '../lib/Board.svelte';
  import BulkBar from '../lib/BulkBar.svelte';
  import Calendar from '../lib/Calendar.svelte';
  import Empty from '../lib/Empty.svelte';
  import Gallery from '../lib/Gallery.svelte';
  import NewTicket from '../lib/NewTicket.svelte';
  import SavedViews from '../lib/SavedViews.svelte';
  import { apply, editable, explain, plan, setOp } from '../lib/bulk';
  import { fetchSmart, fetchSmartList, type SmartDef, type SmartRun } from '../lib/smart';
  import Timeline from '../lib/Timeline.svelte';
  import VirtualRows from '../lib/VirtualRows.svelte';
  import { dateColumn, dayValue, monthOf, validMonth } from '../lib/viewsLayouts';
  import { day } from '../lib/find';
  import { allItems, localIndex, openIndex, syncIndex, type IndexItem } from '../lib/localIndex.svelte';
  import { navigateHref } from '../lib/router.svelte';
  import { ALL, PRIORITIES, groupByParent, isTicket, lines, loadHide, passes, present, saveHide, type Line, type TicketFilter } from '../lib/tickets';
  import {
    cellText,
    choices,
    defaultView,
    basicRegistry,
    fetchRegistry,
    savedRegistry,
    itemHref,
    shape,
    type ColumnDef,
    type KindDef,
    type Registry,
    type SortSpec,
    type ViewDef,
  } from '../lib/registry';

  const RESERVED = new Set(['kind', 'view', 'sort', 'dir', 'q', 'smart', 'month']);
  /** The view id the page's own board layout uses (it is not in the registry's data). */
  const BOARD = 'board';
  /** The kind whose plain list is the Tickets screen. */
  const TICKETS = 'task';
  /** What a smart filter's rows are shown in: the index's own columns, across kinds. */
  const SMART_VIEW: ViewDef = {
    id: 'smart',
    label: 'Smart filter',
    layout: 'table',
    columns: ['id', 'title', 'kind', 'status', 'updated'],
    sort: { column: 'updated', dir: 'desc' },
    filters: [],
  };
  const start = new URLSearchParams(location.search);

  // The registry the server sent, or (when it did not answer) the last good
  // one kept on this device, or plain views over the index's own columns.
  // Rows come from the index, so the screen draws either way.
  let fetched = $state<Registry | null>(null);
  let failed = $state(false);
  let phase = $state<'loading' | 'ready'>('loading');
  const saved = savedRegistry();
  let kindName = $state(start.get('kind') ?? '');
  let viewId = $state(start.get('view') ?? '');
  let q = $state(start.get('q') ?? '');
  /** The calendar's month, `YYYY-MM`; empty is this month. */
  let month = $state(validMonth(start.get('month') ?? '') ?? '');
  let filters = $state<Record<string, string>>(Object.fromEntries([...start.entries()].filter(([k]) => !RESERVED.has(k))));
  let sortOver = $state<SortSpec | null>(
    start.get('sort') ? { column: start.get('sort') ?? '', dir: start.get('dir') === 'desc' ? 'desc' : 'asc' } : null,
  );

  let smartId = $state(start.get('smart') ?? '');
  let smartList = $state<SmartDef[]>([]);
  let smartRun = $state<SmartRun | null>(null);
  let smartPhase = $state<'idle' | 'loading' | 'failed'>('idle');
  /** Rows picked for a bulk edit, by id. */
  const picked = new SvelteSet<string>();
  /** Ids whose board move is in flight. */
  const moving = new SvelteSet<string>();
  let moveError = $state('');

  // ---- the Tickets list ----
  let hideFlynnos = $state(loadHide());
  let more = $state(false);
  let creating = $state(false);
  let createdNote = $state('');
  /** Project groups folded shut, by parent id ('' is "No project"). */
  const collapsed = new SvelteSet<string>();

  let ctl: AbortController | null = null;
  let smartCtl: AbortController | null = null;

  async function loadSmart() {
    smartCtl?.abort();
    if (smartId === '') {
      smartRun = null;
      smartPhase = 'idle';
      return;
    }
    const mine = new AbortController();
    smartCtl = mine;
    smartPhase = 'loading';
    try {
      smartRun = await fetchSmart(smartId, mine.signal);
      smartPhase = 'idle';
    } catch {
      if (mine.signal.aborted) return;
      smartRun = null;
      smartPhase = 'failed';
    }
  }

  // the filter runs again whenever another one is chosen (and on a reload with one in the address)
  $effect(() => {
    void smartId;
    void loadSmart();
  });

  async function load() {
    ctl?.abort();
    ctl = new AbortController();
    phase = 'loading';
    try {
      fetched = await fetchRegistry(ctl.signal);
      failed = false;
    } catch {
      if (ctl.signal.aborted) return;
      // a network failure, a refusal, a 501 or a shape we cannot read
      failed = true;
    }
    phase = 'ready';
  }

  onMount(() => {
    void load();
    void openIndex().then(() => syncIndex());
    // the names of the smart filters; if the server lists none, none are offered
    void fetchSmartList()
      .then((l) => (smartList = l))
      .catch(() => (smartList = []));
    return () => {
      ctl?.abort();
      smartCtl?.abort();
    };
  });

  const items = $derived.by((): IndexItem[] => {
    void localIndex.version;
    return allItems();
  });

  const reg = $derived.by((): Registry | null => {
    if (fetched) return fetched;
    if (!failed) return null;
    return saved ?? basicRegistry([...new Set(items.map((i) => i.kind))]);
  });
  const source = $derived(fetched ? 'server' : failed ? (saved ? 'saved' : 'basic') : null);

  const counts = $derived.by(() => {
    const m: Record<string, number> = {};
    for (const i of items) m[i.kind] = (m[i.kind] ?? 0) + 1;
    return m;
  });

  /** Kinds with something in them, plus the one open. */
  const kind = $derived.by((): KindDef | null => {
    if (!reg) return null;
    return (
      reg.kinds.find((k) => k.name === kindName) ?? reg.kinds.find((k) => (counts[k.name] ?? 0) > 0) ?? reg.kinds[0] ?? null
    );
  });
  const kindList = $derived((reg?.kinds ?? []).filter((k) => (counts[k.name] ?? 0) > 0 || k.name === kind?.name));

  const smartOn = $derived(smartId !== '');
  /** The kind's status list, when it has one: that is what a board has columns for. */
  const statusField = $derived(kind?.fields.find((f) => f.name === 'status' && f.type === 'select' && (f.options?.length ?? 0) > 0) ?? null);
  const boardable = $derived(!smartOn && statusField !== null);
  const board = $derived(boardable && viewId === BOARD);

  const view = $derived.by((): ViewDef | null => {
    if (!kind) return null;
    if (smartOn) return SMART_VIEW;
    return kind.views.find((v) => v.id === viewId) ?? defaultView(kind);
  });

  const colOf = (name: string): ColumnDef | undefined => reg?.columns.find((c) => c.name === name);
  // The date layouts place an item by the first `date` column the view lists.
  const dateCol = $derived(view && reg ? dateColumn(view.columns, reg.columns) : null);
  const dateOf = $derived.by(() => {
    const name = dateCol?.name ?? '';
    return (i: IndexItem): string | null => dayValue(cellText(i, name));
  });
  const today = $derived(day(Date.now()) ?? '');
  const showMonth = $derived(month || monthOf(today));
  /** The date column's own words for "by ...": the index's last change reads "last change". */
  const dateBy = $derived(dateCol?.name === 'updated' ? 'last change' : (dateCol?.label.toLowerCase() ?? ''));
  const filterCols = $derived((view?.filters ?? []).map(colOf).filter((c): c is ColumnDef => c !== undefined));
  const sortCols = $derived((view?.columns ?? []).map(colOf).filter((c): c is ColumnDef => c !== undefined && c.sort));

  // Only a sort the view can offer applies (a stale address cannot sort by
  // something the view does not list), and only a filter value that is one of
  // the choices (a value nothing has matches nothing and hides the page).
  const sort = $derived.by((): SortSpec | null => {
    const ok = (s: SortSpec | null | undefined) =>
      s && (sortCols.some((c) => c.name === s.column) || s.column === view?.sort?.column) ? s : null;
    return ok(sortOver) ?? ok(view?.sort);
  });
  /** The timeline's days run newest first, unless the view sorts its date column the other way. */
  const dayDir = $derived<'asc' | 'desc'>(sort && sort.column === dateCol?.name ? sort.dir : 'desc');
  const active = $derived.by(() => {
    const f: Record<string, string> = {};
    for (const c of filterCols) {
      const v = filters[c.name] ?? '';
      f[c.name] = v !== '' && kind && choices(items, kind.name, c.name).includes(v) ? v : '';
    }
    return f;
  });
  /** Changes when the rows are a different set (not when the index refreshes): the list starts at the top. */
  const resetKey = $derived(`${smartId}|${kind?.name}|${view?.id}|${q}|${JSON.stringify(active)}`);
  const total = $derived(smartOn ? (smartRun?.rows.length ?? 0) : kind ? (counts[kind.name] ?? 0) : 0);
  const rows = $derived(
    smartOn
      ? shape(smartRun?.rows ?? [], { kind: '', q, filters: {}, sort })
      : kind
        ? shape(items, { kind: kind.name, q, filters: active, sort })
        : [],
  );
  /** The Tickets list was asked for (known before the registry answers, so the heading does not flicker). */
  const ticketsAsked = $derived(kindName === TICKETS && viewId === '' && smartId === '');
  const tickets = $derived(ticketsAsked && kind?.name === TICKETS);
  const byId = $derived.by(() => {
    // a plain Map on purpose: rebuilt whole when the items change, never written after
    // eslint-disable-next-line svelte/prefer-svelte-reactivity
    const m = new Map<string, IndexItem>();
    for (const i of items) m.set(i.id, i);
    return m;
  });
  // every ticket kind is listed (the address keeps `kind=task`, the menu's own)
  const taskItems = $derived(tickets ? items.filter(isTicket) : []);
  const tFilter = $derived<TicketFilter>({
    status: filters.status ?? '',
    priority: filters.priority ?? '',
    category: filters.category ?? '',
    kind: filters.type ?? '',
    hideFlynnos,
  });
  const tRows = $derived(
    tickets ? shape(taskItems, { kind: '', q, filters: {}, sort: { column: 'updated', dir: 'desc' } }).filter((i) => passes(i, tFilter)) : [],
  );
  const tLines = $derived(lines(groupByParent(tRows, byId), collapsed));
  const tResetKey = $derived(`tickets|${q}|${JSON.stringify(tFilter)}`);
  const withPicked = (list: string[], v: string) => (v && !list.includes(v) ? [...list, v] : list);
  const statusChoices = $derived(
    withPicked([...new Set([...(statusField?.options ?? []), ...present(taskItems, 'status')])], tFilter.status === ALL ? '' : tFilter.status),
  );
  const categoryChoices = $derived(withPicked(present(taskItems, 'category'), tFilter.category));
  const kindChoices = $derived(withPicked(present(taskItems, 'kind'), tFilter.kind));
  /** The categories a new ticket may take: every one in use on this device, across kinds. */
  const allCategories = $derived(tickets ? present(items, 'category') : []);
  const tNarrowed = $derived(q.trim() !== '' || tFilter.status !== '' || tFilter.priority !== '' || tFilter.category !== '' || tFilter.kind !== '' || hideFlynnos);

  function setFilter(name: string, value: string) {
    filters[name] = value;
  }

  function setHide(on: boolean) {
    hideFlynnos = on;
    saveHide(on);
  }

  function toggleGroup(key: string) {
    if (collapsed.has(key)) collapsed.delete(key);
    else collapsed.add(key);
  }

  /** Back to the plain Tickets list from a layout or a smart filter picked under More. */
  function backToTickets() {
    picked.clear();
    smartId = '';
    kindName = TICKETS;
    viewId = '';
    sortOver = null;
    more = false;
  }

  function created(id: string) {
    creating = false;
    void syncIndex();
    if (id && reg) {
      navigateHref(itemHref(reg, id));
    } else {
      createdNote = 'Created. It shows in the list once this device has synced.';
    }
  }

  const ticketMeta = (i: IndexItem) => [i.id, i.status, i.priority, i.category].filter(Boolean).join(' · ');

  const smartLabel = $derived(smartList.find((d) => d.id === smartId)?.label ?? smartRun?.label ?? smartId);
  const narrowed = $derived(q.trim() !== '' || Object.values(active).some((v) => v !== ''));

  // The URL carries the choices (replace, not push: a filter is not a step).
  // The same text is what a saved view keeps.
  const query = $derived.by(() => {
    if (!kind || !view) return '';
    // a plain object on purpose: it is built and written to the address, never read by the page
    // eslint-disable-next-line svelte/prefer-svelte-reactivity
    const p = new URLSearchParams();
    if (tickets) {
      p.set('kind', kind.name);
      if (q.trim()) p.set('q', q.trim());
      for (const k of ['type', 'status', 'priority', 'category']) if (filters[k]) p.set(k, filters[k]!);
      return p.toString();
    }
    if (smartOn) {
      p.set('smart', smartId);
    } else {
      p.set('kind', kind.name);
      if (board) p.set('view', BOARD);
      // a tickets layout always names itself: with none the address is the plain Tickets list
      else if (view.id !== defaultView(kind).id || kind.name === TICKETS) p.set('view', view.id);
      if (view.layout === 'calendar' && !board && month) p.set('month', month);
    }
    if (sortOver && sort?.column === sortOver.column) {
      p.set('sort', sortOver.column);
      p.set('dir', sortOver.dir);
    }
    if (q.trim()) p.set('q', q.trim());
    if (!smartOn) for (const c of filterCols) if (filters[c.name]) p.set(c.name, filters[c.name]!);
    return p.toString();
  });

  $effect(() => {
    if (phase !== 'ready' || query === '') return;
    // keep the history step's state: it names the menu entry that opened it
    history.replaceState(history.state, '', `${location.pathname}?${query}`);
  });

  /** Put a saved view's choices back. */
  function restore(qs: string) {
    const p = new URLSearchParams(qs);
    kindName = p.get('kind') ?? '';
    viewId = p.get('view') ?? '';
    q = p.get('q') ?? '';
    month = validMonth(p.get('month') ?? '') ?? '';
    filters = Object.fromEntries([...p.entries()].filter(([k]) => !RESERVED.has(k)));
    sortOver = p.get('sort') ? { column: p.get('sort') ?? '', dir: p.get('dir') === 'desc' ? 'desc' : 'asc' } : null;
    smartId = p.get('smart') ?? '';
    picked.clear();
  }

  function pickSmart(id: string) {
    smartId = smartId === id ? '' : id;
    sortOver = null;
    q = '';
    picked.clear();
  }

  // ---- bulk edit and the board move ----

  // In the order the rows were picked (a set remembers it), so the change is
  // planned in that order whatever way the list is sorted.
  const pickedRows = $derived.by(() => {
    const byId = new Map(rows.map((r) => [r.id, r]));
    return [...picked].flatMap((id) => {
      const r = byId.get(id);
      return r ? [r] : [];
    });
  });
  /** The one kind the picked rows share, or null (several kinds have different fields, so no bulk edit). */
  const pickedKind = $derived.by((): KindDef | null => {
    const first = pickedRows[0];
    if (!first || pickedRows.some((r) => r.kind !== first.kind)) return null;
    return reg?.kinds.find((k) => k.name === first.kind) ?? null;
  });

  function toggle(id: string, on: boolean) {
    if (on) picked.add(id);
    else picked.delete(id);
  }

  function toggleAll(on: boolean) {
    picked.clear();
    if (on) for (const r of rows) picked.add(r.id);
  }

  /** After anything was written: fresh rows, and a fresh run of the smart filter. */
  async function refresh() {
    await syncIndex();
    if (smartOn) await loadSmart();
  }

  async function move(item: IndexItem, status: string) {
    if (!editable(item)) {
      moveError = `${item.id} can't be edited: it has no version. Nothing was written.`;
      return;
    }
    moving.add(item.id);
    moveError = '';
    const why = `move ${item.id} to ${status} on the board`;
    try {
      const p = await plan([setOp(item, 'status', status)], why);
      await apply(p.planId, why);
      await refresh();
    } catch (e) {
      moveError = explain(e);
    } finally {
      moving.delete(item.id);
    }
  }

  function pickKind(name: string) {
    picked.clear();
    kindName = name;
    // the kind picker is on the full Views screen: picking tickets there keeps
    // a layout (the plain Tickets list is the menu's, at `?kind=task`)
    const k = reg?.kinds.find((x) => x.name === name);
    viewId = name === TICKETS && k ? defaultView(k).id : '';
    sortOver = null;
    filters = {};
    q = '';
  }

  function pickView(id: string) {
    picked.clear();
    viewId = id;
    sortOver = null;
  }

  function sortBy(column: string) {
    const cur = sort;
    sortOver = { column, dir: cur && cur.column === column && cur.dir === 'asc' ? 'desc' : 'asc' };
  }

  function flip() {
    if (sort) sortOver = { column: sort.column, dir: sort.dir === 'asc' ? 'desc' : 'asc' };
  }

  function clear() {
    q = '';
    filters = {};
  }

  /** Clear the words and filters of the Tickets list, the Hide FlynnOS tick too. */
  function clearTickets() {
    clear();
    setHide(false);
  }

  // Table columns: a width in pixels per column; the title takes the rest.
  const WIDTH: Record<string, number> = { id: 96, title: 280, kind: 120, status: 120, tags: 200, updated: 112 };
  const widthOf = (name: string) => WIDTH[name] ?? 140;
  const PICK = 48;
  const template = $derived(
    `${PICK}px ${(view?.columns ?? []).map((c) => (c === 'title' ? `minmax(${widthOf(c)}px,1fr)` : `${widthOf(c)}px`)).join(' ')}`,
  );
  const minWidth = $derived((view?.columns ?? []).reduce((n, c) => n + widthOf(c) + 12, 24 + PICK + 12));
  const allPicked = $derived(rows.length > 0 && rows.every((r) => picked.has(r.id)));

  const listMeta = (i: IndexItem, v: ViewDef) =>
    v.columns
      .filter((c) => c !== 'title')
      .map((c) => cellText(i, c))
      .filter(Boolean)
      .join(' · ');

  const synced = $derived.by(() => {
    if (localIndex.state === 'offline') return 'Offline: showing the copy on this device';
    if (localIndex.syncedAt === null) return localIndex.state === 'syncing' ? 'Syncing' : 'Not synced yet';
    return `Synced ${day(localIndex.syncedAt)}`;
  });

  const label = $derived(
    smartOn ? `${smartLabel}, table` : kind ? `${kind.label}, ${board ? 'board' : (view?.label.toLowerCase() ?? '')}` : 'Items',
  );
</script>

<div class="page">
  <div class="titlebar">
    <h1>{ticketsAsked ? 'Tickets' : 'Views'}</h1>
    {#if tickets}
      <button class="btn btn-primary" type="button" data-new-ticket-open onclick={() => ((createdNote = ''), (creating = true))}>New ticket</button>
    {/if}
  </div>

  {#if phase === 'loading'}
    <p class="note" role="status">Loading the views</p>
  {:else if !reg || !kind || !view}
    <Empty title="Nothing to show yet" why="The server sent no views and this device holds no items to draw plain ones from. It fills when the server answers." />
    <div><button class="btn" type="button" onclick={() => void load()}>Try again</button></div>
  {:else}
    {#if source === 'saved'}
      <p class="note" role="status" data-views-source="saved">The server did not answer, so these are the views last saved on this device.</p>
    {:else if source === 'basic'}
      <p class="note" role="status" data-views-source="basic">The server sent no views, so these are plain ones made from the items on this device.</p>
    {/if}
    {#if tickets}
      {@render ticketsScreen()}
    {:else}
    {#if kindName === TICKETS}
      <div><button class="btn" type="button" data-back-to-tickets onclick={backToTickets}>Back to the ticket list</button></div>
    {/if}
    {#if smartList.length > 0}
      <div class="seg" role="group" aria-label="Smart filters" data-smart>
        {#each smartList as d (d.id)}
          <button class="btn seg-btn" type="button" aria-pressed={d.id === smartId} data-smart-id={d.id} onclick={() => pickSmart(d.id)}>{d.label}</button>
        {/each}
      </div>
    {/if}
    <SavedViews {query} onopen={restore} />
    <div class="controls">
      {#if !smartOn}
        <label class="field">
          <span>Kind</span>
          <select value={kind.name} onchange={(e) => pickKind(e.currentTarget.value)}>
            {#each kindList as k (k.name)}
              <option value={k.name}>{k.label} ({counts[k.name] ?? 0})</option>
            {/each}
          </select>
        </label>

        {#if kind.views.length > 1 || boardable}
          <div class="seg" role="group" aria-label="Layout">
            {#each kind.views as v (v.id)}
              <button class="btn seg-btn" type="button" aria-pressed={v.id === view.id && !board} onclick={() => pickView(v.id)}>{v.label}</button>
            {/each}
            {#if boardable}
              <button class="btn seg-btn" type="button" aria-pressed={board} onclick={() => pickView(BOARD)}>Board</button>
            {/if}
          </div>
        {/if}
      {/if}

      <label class="field grow">
        <span>Search these</span>
        <input type="search" bind:value={q} placeholder="Words in the id, title, status or tags" autocomplete="off" />
      </label>

      {#if !smartOn}
        {#each filterCols as c (c.name)}
          <label class="field">
            <span>{c.label}</span>
            <select value={active[c.name] ?? ''} onchange={(e) => (filters[c.name] = e.currentTarget.value)}>
              <option value="">All</option>
              {#each choices(items, kind.name, c.name) as v (v)}
                <option value={v}>{v}</option>
              {/each}
            </select>
          </label>
        {/each}
      {/if}

      {#if sortCols.length > 0 && !board}
        <div class="field sortbox">
          <span>Sort</span>
          <div class="sortrow">
            <select
              aria-label="Sort by"
              value={sort?.column ?? ''}
              onchange={(e) => (sortOver = { column: e.currentTarget.value, dir: sort?.dir ?? 'asc' })}
            >
              {#each sortCols as c (c.name)}
                <option value={c.name}>{c.label}</option>
              {/each}
            </select>
            <button class="btn" type="button" onclick={flip} aria-label={sort?.dir === 'desc' ? 'Descending, press for ascending' : 'Ascending, press for descending'}>
              {sort?.dir === 'desc' ? 'Z to A' : 'A to Z'}
            </button>
          </div>
        </div>
      {/if}
    </div>

    {#if smartOn}
      <p class="note" role="status" data-smart-note>
        {#if smartPhase === 'loading'}
          Running {smartLabel}.
        {:else if smartPhase === 'failed'}
          Could not run {smartLabel}.
        {:else if smartRun}
          {smartLabel}: {smartRun.total} {smartRun.total === 1 ? 'match' : 'matches'}{smartRun.truncated ? `, the first ${smartRun.rows.length} shown` : ''}.
        {/if}
      </p>
    {/if}

    {#if !board}
      <BulkBar items={pickedRows} kind={pickedKind} onchanged={refresh} onclear={() => picked.clear()} />
    {/if}
    {#if moveError}<p class="note bad" role="alert" data-move-error>{moveError}</p>{/if}

    {#if smartOn && smartPhase === 'failed'}
      <Empty title="Could not run this filter" why="The server did not answer, or does not have this filter. Nothing is shown rather than a guess." />
      <div><button class="btn" type="button" onclick={() => void loadSmart()}>Try again</button></div>
    {:else if smartOn && smartPhase === 'loading' && !smartRun}
      <p class="note" role="status">Running the filter</p>
    {:else if total === 0}
      <Empty
        title={smartOn ? 'Nothing matches' : `No ${kind.label.toLowerCase()} here`}
        why={smartOn
          ? `No item fits ${smartLabel} right now.`
          : localIndex.state === 'ok'
            ? `The copy on this device holds no ${kind.label.toLowerCase()}.`
            : 'The copy on this device holds none yet. It fills from the server when you are online.'}
      />
    {:else if rows.length === 0}
      <Empty title="Nothing matches" why="No item of this kind fits the words and filters above." />
      {#if narrowed}<div><button class="btn" type="button" onclick={clear}>Clear the filters</button></div>{/if}
    {:else if board && statusField}
      <Board columns={statusField.options ?? []} {rows} href={(id) => itemHref(reg, id)} onmove={move} {moving} {label} />
    {:else if (view.layout === 'calendar' || view.layout === 'timeline') && !dateCol}
      <Empty title={`This ${view.layout} has no date to use`} why="The view lists no date column, so there is nothing to place items by. Nothing is guessed." />
    {:else if view.layout === 'calendar'}
      <Calendar {rows} {dateOf} by={dateBy} month={showMonth} {today} onmonth={(m) => (month = m)} href={(id) => itemHref(reg, id)} {label} />
    {:else if view.layout === 'timeline'}
      <div class="box">
        <Timeline {rows} {dateOf} dir={dayDir} href={(id) => itemHref(reg, id)} {label} {resetKey} />
      </div>
    {:else if view.layout === 'gallery'}
      <div class="box">
        <Gallery {rows} href={(id) => itemHref(reg, id)} {label} {resetKey} />
      </div>
    {:else}
      <div class="box">
        {#if view.layout === 'table'}
          <VirtualRows layout="table" items={rows} {resetKey} rowHeight={48} {label} itemKey={(i) => i.id} columns={template} {minWidth} header={tableHead} row={tableRow} />
        {:else}
          <VirtualRows layout="list" items={rows} {resetKey} rowHeight={64} {label} itemKey={(i) => i.id} columns={`${PICK}px minmax(0,1fr)`} row={listRow} />
        {/if}
      </div>
    {/if}
    <p class="note" role="status" data-views-footer>
      {#if smartOn}
        {rows.length} of {total} shown. {synced}.
      {:else}
        {rows.length} of {total} {kind.label.toLowerCase()}. {synced}.
      {/if}
    </p>
    {/if}
  {/if}
</div>

{#if creating}
  <NewTicket open={creating} categories={allCategories} onclose={() => (creating = false)} oncreated={created} />
{/if}

{#snippet ticketsScreen()}
  <div class="controls" data-tickets-controls>
    <label class="field grow">
      <span>Search tickets</span>
      <input type="search" bind:value={q} placeholder="Words in the id, title, status or tags" autocomplete="off" />
    </label>
    <label class="field">
      <span>Status</span>
      <select value={tFilter.status} onchange={(e) => setFilter('status', e.currentTarget.value)}>
        <option value="">Open</option>
        <option value={ALL}>All</option>
        {#each statusChoices as v (v)}
          <option value={v}>{v}</option>
        {/each}
      </select>
    </label>
    <label class="field">
      <span>Priority</span>
      <select value={tFilter.priority} onchange={(e) => setFilter('priority', e.currentTarget.value)}>
        <option value="">Any</option>
        {#each PRIORITIES as v (v)}
          <option value={v}>{v}</option>
        {/each}
      </select>
    </label>
    <label class="field">
      <span>Kind</span>
      <select value={tFilter.kind} onchange={(e) => setFilter('type', e.currentTarget.value)}>
        <option value="">Any</option>
        {#each kindChoices as v (v)}
          <option value={v}>{v}</option>
        {/each}
      </select>
    </label>
    <label class="field">
      <span>Category</span>
      <select value={tFilter.category} onchange={(e) => setFilter('category', e.currentTarget.value)}>
        <option value="">Any</option>
        {#each categoryChoices as v (v)}
          <option value={v}>{v}</option>
        {/each}
      </select>
    </label>
    <label class="tick">
      <input type="checkbox" checked={hideFlynnos} onchange={(e) => setHide(e.currentTarget.checked)} />
      <span>Hide FlynnOS</span>
    </label>
    <button class="btn" type="button" aria-expanded={more} aria-controls="tickets-more" onclick={() => (more = !more)}>More</button>
  </div>

  {#if more}
    <div class="more" id="tickets-more" data-tickets-more>
      {#if kind && (kind.views.length > 0 || boardable)}
        <div class="seg" role="group" aria-label="Other layouts">
          {#each kind.views as v (v.id)}
            <button class="btn seg-btn" type="button" onclick={() => pickView(v.id)}>{v.label}</button>
          {/each}
          {#if boardable}
            <button class="btn seg-btn" type="button" onclick={() => pickView(BOARD)}>Board</button>
          {/if}
        </div>
      {/if}
      {#if smartList.length > 0}
        <div class="seg" role="group" aria-label="Smart filters" data-smart>
          {#each smartList as d (d.id)}
            <button class="btn seg-btn" type="button" data-smart-id={d.id} onclick={() => pickSmart(d.id)}>{d.label}</button>
          {/each}
        </div>
      {/if}
      <SavedViews {query} onopen={restore} />
    </div>
  {/if}

  {#if createdNote}<p class="note" role="status" data-created-note>{createdNote}</p>{/if}

  {#if taskItems.length === 0}
    <Empty
      title="No tickets here"
      why={localIndex.state === 'ok' ? 'The copy on this device holds no tickets.' : 'The copy on this device holds none yet. It fills from the server when you are online.'}
    />
  {:else if tRows.length === 0}
    <Empty title="Nothing matches" why={`No ticket fits the words and filters above${hideFlynnos ? ' (FlynnOS tickets are hidden)' : ''}.`} />
    {#if tNarrowed}<div><button class="btn" type="button" onclick={clearTickets}>Clear the filters</button></div>{/if}
  {:else}
    <div class="box">
      <VirtualRows
        layout="list"
        items={tLines}
        resetKey={tResetKey}
        rowHeight={64}
        label="Tickets by project"
        itemKey={(l) => (l.head ? `group:${l.group.key}` : l.item.id)}
        row={ticketLine}
      />
    </div>
  {/if}
  <p class="note" role="status" data-views-footer>{tRows.length} of {taskItems.length} tickets shown. {synced}.</p>
{/snippet}

{#snippet ticketLine(l: Line)}
  {#if l.head}
    <button
      class="ghead"
      type="button"
      aria-expanded={l.open}
      aria-label={`${l.group.label}, ${l.group.rows.length} ${l.group.rows.length === 1 ? 'ticket' : 'tickets'}`}
      data-group={l.group.key || 'none'}
      onclick={() => toggleGroup(l.group.key)}
    >
      <span class="chev" aria-hidden="true">{l.open ? '▾' : '▸'}</span>
      <span class="gname">{l.group.label}</span>
      <span class="gcount" aria-hidden="true">{l.group.rows.length}</span>
    </button>
  {:else if reg}
    <a class="lrow" href={itemHref(reg, l.item.id)} data-ticket={l.item.id}>
      <span class="ltitle">{l.item.title || '(untitled)'}</span>
      <span class="lmeta">{ticketMeta(l.item)}</span>
    </a>
  {/if}
{/snippet}

{#snippet pick(i: IndexItem)}
  <label class="pick">
    <input type="checkbox" aria-label={`Pick ${i.id}`} checked={picked.has(i.id)} onchange={(e) => toggle(i.id, e.currentTarget.checked)} />
  </label>
{/snippet}

{#snippet tableHead()}
  <span role="columnheader">
    <label class="pick">
      <input type="checkbox" aria-label="Pick all shown rows" checked={allPicked} onchange={(e) => toggleAll(e.currentTarget.checked)} />
    </label>
  </span>
  {#each view?.columns ?? [] as name (name)}
    {@const c = colOf(name)}
    <span role="columnheader" aria-sort={sort?.column === name ? (sort.dir === 'asc' ? 'ascending' : 'descending') : undefined}>
      {#if c?.sort}
        <button class="hbtn" type="button" onclick={() => sortBy(name)}>
          {c.label}{sort?.column === name ? (sort.dir === 'asc' ? ' ▲' : ' ▼') : ''}
        </button>
      {:else}
        <span class="hlabel">{c?.label ?? name}</span>
      {/if}
    </span>
  {/each}
{/snippet}

{#snippet tableRow(i: IndexItem)}
  <span role="cell" class="cell">{@render pick(i)}</span>
  {#each view?.columns ?? [] as name (name)}
    <span role="cell" class="cell" data-col={name}>
      {#if (name === 'id' || name === 'title') && reg}
        <a class="fill" href={itemHref(reg, i.id)}>{cellText(i, name)}</a>
      {:else if name === 'status' && i.status}
        <span class="pill">{i.status}</span>
      {:else}
        <span class="clip">{cellText(i, name)}</span>
      {/if}
    </span>
  {/each}
{/snippet}

{#snippet listRow(i: IndexItem)}
  {#if reg && view}
    {@render pick(i)}
    <a class="lrow" href={itemHref(reg, i.id)}>
      <span class="ltitle">{i.title || '(untitled)'}</span>
      <span class="lmeta">{i.id}{listMeta(i, view) ? ` · ${listMeta(i, view)}` : ''}</span>
    </a>
  {/if}
{/snippet}

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    min-width: 0;
  }

  .titlebar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    flex-wrap: wrap;
  }

  .titlebar h1 {
    margin: 0;
  }

  .titlebar .btn {
    min-height: 44px;
  }

  .tick {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    font-size: var(--fs-s);
    color: var(--text);
    cursor: pointer;
  }

  .tick input {
    width: 24px;
    height: 24px;
  }

  .controls > .btn,
  .more .btn {
    min-height: 44px;
  }

  .more {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }

  .ghead {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 100%;
    height: 100%;
    min-height: 44px;
    padding: 0;
    background: transparent;
    border: 0;
    color: var(--text);
    font-weight: 600;
    text-align: left;
    cursor: pointer;
  }

  .chev {
    width: 1.25rem;
    color: var(--text-dim);
  }

  .gname {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .gcount {
    color: var(--text-dim);
    font-size: var(--fs-s);
    font-weight: 400;
  }

  .controls {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--sp-3);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-dim);
    min-width: 0;
  }

  .grow {
    flex: 1 1 14rem;
  }

  select,
  input[type='search'] {
    min-height: 44px;
    font-size: 16px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
    min-width: 0;
  }

  .sortrow {
    display: flex;
    gap: var(--sp-2);
  }

  .seg {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
  }

  .seg-btn[aria-pressed='true'] {
    border-color: var(--live);
    background: var(--live-soft);
    color: var(--live);
  }

  /* the rows need a height: the scroller fills it */
  .box {
    height: min(68dvh, 720px);
    min-height: 280px;
  }

  .note {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .hbtn {
    min-height: 44px;
    padding: 0 var(--sp-1);
    background: transparent;
    border: 0;
    color: var(--text-dim);
    font-weight: 600;
    text-align: left;
    white-space: nowrap;
  }

  .hbtn:hover {
    color: var(--text);
  }

  .hlabel {
    color: var(--text-dim);
    font-weight: 600;
  }

  .cell {
    min-width: 0;
    height: 100%;
    display: flex;
    align-items: center;
  }

  .clip {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-dim);
  }

  .fill {
    display: flex;
    align-items: center;
    width: 100%;
    height: 100%;
    min-height: 44px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text);
  }

  .cell[data-col='id'] .fill {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .pill {
    padding: 2px var(--sp-2);
    border-radius: 999px;
    border: 1px solid var(--line-strong);
    font-size: var(--fs-s);
    white-space: nowrap;
  }

  .pick {
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 44px;
    min-height: 44px;
  }

  .pick input {
    width: 24px;
    height: 24px;
  }

  .bad {
    color: var(--down);
  }

  .lrow {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    height: 100%;
    min-height: 44px;
    min-width: 0;
    color: var(--text);
  }

  .ltitle,
  .lmeta {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .lmeta {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
