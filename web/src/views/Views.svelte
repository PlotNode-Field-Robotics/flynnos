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
  // Tickets (Portal stage 2B, FT-542; redesigned in FT-655): `?kind=task` with
  // no layout or smart filter chosen is the plain Tickets list: a small search
  // box ("/" focuses it), lane pills (Needs you, Waiting, In progress, Ready,
  // Backlog: quick filters with counts from the data), filter chips (status,
  // open by default; priority; kind; area by its label), a "Hide FlynnOS"
  // switch (kept on this device), a pinned "Needs you" group, then tickets in
  // cards under their parent epic ("No epic" last), and a New ticket form.
  // An epic is its group's heading, also with no tickets to show (FT-689): the
  // number (FT-n) opens the epic, anywhere else on the heading folds the group.
  // Its More menu holds the layouts, the ticket smart filters and saved views.
  // Other kinds are unchanged (Codex has its own screen).
  //
  // Layouts (FT-668): List (the grouped list, the default), Table (sortable
  // columns), Timeline (by date on weeks, with a Today line) and Board (one
  // column per status group; a card's move plans and applies a status change).
  // All four are drawn here, inside the Tickets screen, over the same rows the
  // words, lane pills, filter chips and Hide FlynnOS let through, beside the
  // same split pane. The layout is `layout` in the address and kept on this
  // device. (`?kind=task&view=...` still opens the full Views screen.)
  //
  // Split view (FT-656): from 1100 px wide the list sits on the left and the
  // open ticket (views/Item.svelte, as it is) on the right. A row opens its
  // ticket at /i/FT-n without leaving this screen, so the list keeps its
  // scroll, filters and open groups; App.svelte draws this screen for a
  // ticket's address on a wide window. Narrower, a row opens the ticket page.
  // Table, Timeline and Board take the whole width until a ticket or the New
  // form is open (FT-1676).
  //
  // Phone (FT-659): narrower than 1100 px the four filter chips and More fold
  // into one "Filters · N" chip that opens a bottom sheet (lib/Sheet.svelte, a
  // native modal dialog: focus stays inside, Escape or the backdrop closes it)
  // with the same filters as chip groups, Hide FlynnOS, Clear and "Show N
  // tickets"; the header's New button becomes a round ＋ floating bottom right.
  //
  // Resizable split (FT-669): the line between the list and the pane is a
  // separator that drags (pointer capture, no text selection while dragging),
  // moves with the arrow keys and resets on a double-click. Each side keeps a
  // minimum width and the list's width is kept on this device.
  //
  // New ticket in the pane (FT-670): on a wide window New fills the right pane
  // with the full form (lib/TicketForm.svelte); the address carries `new=1`
  // so a reload keeps it. Create opens the new ticket beside the list and
  // shows its row; Cancel or Escape goes back to the ticket shown before (or
  // the empty pane), asking first when something was typed. A phone keeps the
  // sheet (lib/NewTicket.svelte), with the same form inside. A window made
  // narrow while something is typed keeps the pane's form, on its own in the
  // screen: a fresh sheet would lose what was typed (FT-1522).
  import { onMount, tick, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import BlockedMark from '../lib/BlockedMark.svelte';
  import Board from '../lib/Board.svelte';
  import BulkBar from '../lib/BulkBar.svelte';
  import Calendar from '../lib/Calendar.svelte';
  import Empty from '../lib/Empty.svelte';
  import Gallery from '../lib/Gallery.svelte';
  import NewTicket from '../lib/NewTicket.svelte';
  import TicketForm from '../lib/TicketForm.svelte';
  import SavedViews from '../lib/SavedViews.svelte';
  import Sheet from '../lib/Sheet.svelte';
  import { Unconfirmed } from '../lib/api';
  import { apply, editable, explain, plan } from '../lib/bulk';
  import { categories, liveCodes, loadCategories } from '../lib/categories.svelte';
  import { fetchSmart, fetchSmartList, type SmartDef, type SmartRun } from '../lib/smart';
  import Timeline from '../lib/Timeline.svelte';
  import VirtualRows from '../lib/VirtualRows.svelte';
  import Item from './Item.svelte';
  import { dateColumn, dayValue, monthOf, validMonth } from '../lib/viewsLayouts';
  import { day } from '../lib/find';
  import { allItems, localIndex, openIndex, syncIndex, type IndexItem } from '../lib/localIndex.svelte';
  import { hrefFor, itemHref as ticketHref, linkClick, navigateHref, openItem, route } from '../lib/router.svelte';
  import {
    LIST_DEFAULT,
    LIST_MIN,
    clampList,
    isTicketId,
    listMax,
    loadListWidth,
    saveListWidth,
    splitWide,
  } from '../lib/ticketSplit.svelte';
  import {
    ALL,
    BLOCKED,
    EPICS_KEY,
    LANES,
    PRIORITIES,
    STATUS_GROUP_WORDS,
    areaGroups,
    areaLabels,
    blockedText,
    areaOf,
    clockText,
    dueOf,
    dueSoon,
    dueText,
    emptyGroupText,
    groupByParent,
    isBlocked,
    isLane,
    leaveQuestion,
    isStatusGroup,
    isTicket,
    laneOf,
    loadHide,
    needsYou,
    passes,
    present,
    saveHide,
    statusGroup,
    statusWord,
    waitingOf,
    waitingText,
    withLabels,
    type Group,
    type LaneId,
    type StatusGroup,
    type TicketFilter,
      needsItsPage,
    statusMove,
    statusOps,
  } from '../lib/tickets';
  import KindIcon, { TICKET_KINDS, kindWord } from '../lib/KindIcon.svelte';
  import TicketBoard from '../lib/TicketBoard.svelte';
  import TicketTable from '../lib/TicketTable.svelte';
  import TicketTimeline from '../lib/TicketTimeline.svelte';
  import {
    LAYOUTS,
    TICKET_SMART,
    boardColumns,
    firstDir,
    isLayout,
    isTableColumn,
    loadLayout,
    saveLayout,
    sortTickets,
    statusFor,
    type LayoutId,
    type TableColumn,
    type TableSort,
  } from '../lib/ticketLayouts';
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

  const RESERVED = new Set(['kind', 'view', 'sort', 'dir', 'q', 'smart', 'month', 'new', 'layout', 'by']);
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
  // a ticket open beside the list has its own address, so that history step
  // keeps the list's query for a reload (FT-2010)
  const keptList: unknown = route.view === 'item' ? (history.state as { list?: unknown } | null)?.list : undefined;
  const start = new URLSearchParams(typeof keptList === 'string' ? keptList : location.search);

  // The registry the server sent, or (when it did not answer) the last good
  // one kept on this device, or plain views over the index's own columns.
  // Rows come from the index, so the screen draws either way.
  let fetched = $state<Registry | null>(null);
  let failed = $state(false);
  let phase = $state<'loading' | 'ready'>('loading');
  const saved = savedRegistry();
  // a ticket's address on a wide window draws this screen as the Tickets list (FT-656)
  let kindName = $state(start.get('kind') ?? (route.view === 'item' ? TICKETS : ''));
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
  let moreWrap = $state<HTMLElement>();
  let moreBtn = $state<HTMLButtonElement>();
  /** The Tickets layout (FT-668): the address's, else the one kept on this device. */
  let layout = $state<LayoutId>(isLayout(start.get('layout') ?? '') ? (start.get('layout') as LayoutId) : loadLayout());
  const DEFAULT_SORT: TableSort = { column: 'updated', dir: 'desc' };
  /** The table's sort, from the address when it names a column of the table. */
  let tSort = $state<TableSort>(
    isTableColumn(start.get('sort') ?? '')
      ? { column: start.get('sort') as TableColumn, dir: start.get('dir') === 'desc' ? 'desc' : 'asc' }
      : DEFAULT_SORT,
  );
  /** What the timeline places tickets by. */
  let tlBy = $state<'due' | 'updated'>(start.get('by') === 'updated' ? 'updated' : 'due');
  /** The phone's filters sheet (FT-659). */
  let sheetOpen = $state(false);
  let creating = $state(false);
  let createdNote = $state('');
  /** The New ticket form fills the right pane (wide windows; `new=1` in the address, FT-670). */
  let composing = $state(start.get('new') === '1');
  /** The ticket shown in the pane when New was pressed: Cancel goes back to it. */
  let composeFrom: string | null = null;
  /** Something is typed in the pane's form. */
  let formDirty = $state(false);
  /** The form's ticket may have been made, with no clear answer yet: its subject. */
  let maybeMade = $state('');

  // ---- the resizable split (FT-669) ----
  /** The list's width as kept (it is held to the limits of the window when drawn). */
  let listWidth = $state(loadListWidth());
  /** The whole split's width, measured. */
  let splitWidth = $state(0);
  /** A drag in progress: where it started. */
  let drag = $state<{ x: number; w: number } | null>(null);
  /** Epic groups folded shut, by parent id ('' is "No epic"). */
  const collapsed = new SvelteSet<string>();
  let searchBox = $state<HTMLInputElement>();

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
    // every category the server knows, for the Area filter and the New ticket form (FT-685)
    if (ticketsAsked) void loadCategories();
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
  // every ticket kind is listed, epics too (the address keeps `kind=task`, the menu's own);
  // in the List an epic heads its group, and is a row only when Kind is Epic (FT-667, FT-689)
  const epicsAsked = $derived((filters.type ?? '') === 'epic');
  const taskItems = $derived(tickets ? items.filter(isTicket) : []);
  const tFilter = $derived<TicketFilter>({
    status: filters.status ?? '',
    priority: filters.priority ?? '',
    category: filters.category ?? '',
    kind: filters.type ?? '',
    hideFlynnos,
  });
  /** The tickets that pass the words and filters, before a lane pill narrows them (the pills count these). */
  const tBase = $derived(
    tickets ? shape(taskItems, { kind: '', q, filters: {}, sort: { column: 'updated', dir: 'desc' } }).filter((i) => passes(i, tFilter)) : [],
  );
  const lane = $derived<LaneId | ''>(isLane(filters.lane ?? '') ? (filters.lane as LaneId) : '');
  /** The server says which tickets need Flynn (FT-654); an older server says nothing and no group or count is shown. */
  const needsKnown = $derived(taskItems.some((i) => needsYou(i) !== null));
  const laneCounts = $derived.by(() => {
    const c: Record<LaneId, number> = { needs: 0, waiting: 0, progress: 0, ready: 0, ideas: 0 };
    for (const i of tBase) {
      const l = laneOf(i);
      if (l) c[l] += 1;
    }
    return c;
  });
  const tRows = $derived(lane === '' ? tBase : tBase.filter((i) => laneOf(i) === lane));
  /** Pinned on top in amber; not repeated in their epic's group. An epic that needs Flynn stays a heading, marked in amber. */
  const isPinned = (i: IndexItem) => needsYou(i) === true && (epicsAsked || i.kind !== 'epic');
  const needRows = $derived(tRows.filter(isPinned));
  const tGroups = $derived.by((): Group[] => {
    const rest = tRows.filter((i) => !isPinned(i));
    if (!epicsAsked) return groupByParent(rest, byId);
    // only epics are asked for: plain rows in one group, not headings with nothing under them
    return rest.length > 0 ? [{ key: EPICS_KEY, title: 'Epics', label: 'Epics', rows: rest }] : [];
  });
  /** Everything under each parent on this device, shown or not: what an empty group's words go by. */
  const childrenOf = $derived.by(() => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity
    const m = new Map<string, IndexItem[]>();
    for (const i of taskItems) {
      if (!i.parent) continue;
      const g = m.get(i.parent);
      if (g) g.push(i);
      else m.set(i.parent, [i]);
    }
    return m;
  });
  /** An epic's title for a parent id (its id when the copy has no title). */
  const epicTitle = (id: string) => byId.get(id)?.title || id;
  const tSorted = $derived(layout === 'table' ? sortTickets(tRows, tSort, epicTitle) : tRows);
  const boardCols = $derived(boardColumns(tFilter.status));
  /** The smart filters that ask about tickets ("Recent decisions" and "Shop & fleet" stay on All screens). */
  const ticketSmart = $derived(smartList.filter((d) => TICKET_SMART.has(d.id)));
  const withPicked = (list: string[], v: string) => (v && !list.includes(v) ? [...list, v] : list);
  /** Status by group in words (FT-667: no raw codes, so no second "open"); an exact status from an older link is kept as picked. */
  const statusChoices = $derived<[string, string][]>([
    ['', 'Open'],
    [ALL, 'All'],
    [BLOCKED, 'Blocked'],
    ...STATUS_GROUP_WORDS,
    ...(tFilter.status !== '' && tFilter.status !== ALL && tFilter.status !== BLOCKED && !isStatusGroup(tFilter.status)
      ? [[tFilter.status, statusWord(tFilter.status)] as [string, string]]
      : []),
  ]);
  const areaWords = $derived.by(() => {
    const words = withLabels(areaLabels(taskItems), categories.list);
    // what a count on Categories links to (FT-1677)
    const c = tFilter.category;
    if (c.endsWith('.*')) words.set(c, `${words.get(c.slice(0, -2)) ?? c.slice(0, -2)}, with sub-categories`);
    else if (c === 'unsorted') words.set(c, 'Unsorted');
    return words;
  });
  /**
   * The codes the Area filter offers: every category not hidden, and any the
   * tickets here are in (a hidden one too, so its tickets can be found). With
   * no list from the server, only the latter.
   */
  const areaCodes = $derived([...new Set([...(liveCodes(categories.list) ?? []), ...present(taskItems, 'category')])]);
  /** Area choices by top-level area (FlynnOS › its sub-areas); Hide FlynnOS leaves FlynnOS's out. */
  const areaChoices = $derived(
    areaGroups(withPicked(areaCodes, tFilter.category), taskItems, areaWords, hideFlynnos, tFilter.category),
  );
  /** Every ticket kind in its order, then any other kind on this device. */
  const kindChoices = $derived(withPicked([...TICKET_KINDS, ...present(taskItems, 'kind').filter((k) => !TICKET_KINDS.includes(k))], tFilter.kind));
  const allAreaWords = $derived(withLabels(areaLabels(tickets ? items : []), categories.list));
  const tNarrowed = $derived(
    q.trim() !== '' || tFilter.status !== '' || tFilter.priority !== '' || tFilter.category !== '' || tFilter.kind !== '' || hideFlynnos || lane !== '',
  );
  /** The list beside the open ticket (wide windows only). */
  const split = $derived(splitWide.current && ticketsAsked);
  /** Narrower than the split (a phone): the filters sit in a sheet and New floats (FT-659). */
  const narrow = $derived(!splitWide.current);
  /** How many of the sheet's four filters are set (Open, the default status, is not one). */
  const setCount = $derived([tFilter.status, tFilter.priority, tFilter.kind, tFilter.category].filter((v) => v !== '').length);
  /** The ticket open in the right pane (its row is marked). */
  const openId = $derived(route.view === 'item' && isTicketId(route.id) ? route.id : null);
  /** Table, Timeline and Board take the whole width until a ticket or the New form opens (FT-1676). */
  const full = $derived(split && layout !== 'list' && !openId && !composing);

  function setFilter(name: string, value: string) {
    filters[name] = value;
  }

  /** The sheet's Clear: its four filters and Hide FlynnOS (not the words or the lane). */
  function clearSheet() {
    for (const k of ['status', 'priority', 'type', 'category']) filters[k] = '';
    setHide(false);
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
    sheetOpen = false;
    smartId = '';
    kindName = TICKETS;
    viewId = '';
    sortOver = null;
    more = false;
  }

  function setLane(l: LaneId | '') {
    filters.lane = l;
  }

  /** Pick a Tickets layout (FT-668): drawn here, kept in the address and on this device. */
  function setLayout(l: LayoutId) {
    layout = l;
    more = false;
    sheetOpen = false;
    moveError = '';
  }

  // the layout in use is the one kept on this device (picked, or from a link), so a ticket's address brings it back
  $effect(() => {
    if (ticketsAsked) saveLayout(layout);
  });

  function sortTable(c: TableColumn) {
    tSort = tSort.column === c ? { column: c, dir: tSort.dir === 'asc' ? 'desc' : 'asc' } : { column: c, dir: firstDir(c) };
  }

  /** A board card moved to a status group: the kind's own status in that group, planned and applied. */
  async function moveTicket(item: IndexItem, group: StatusGroup) {
    const status = statusFor(item.kind, group);
    if (!status) {
      moveError = `A ${kindWord(item.kind).toLowerCase()} has no ${group === 'todo' ? 'to do' : group} status, so ${item.id} stays where it is. Nothing was written.`;
      return;
    }
    await move(item, status);
  }

  // the More menu closes on Escape (focus back on More) and on a click outside it
  $effect(() => {
    if (!more) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      more = false;
      moreBtn?.focus();
    };
    const onDown = (e: PointerEvent) => {
      if (moreWrap && e.target instanceof Node && !moreWrap.contains(e.target)) more = false;
    };
    addEventListener('keydown', onKey);
    addEventListener('pointerdown', onDown);
    return () => {
      removeEventListener('keydown', onKey);
      removeEventListener('pointerdown', onDown);
    };
  });

  /** Back to the list's own address (a layout or a saved view picked while a ticket is open beside it). */
  function toList() {
    if (route.view !== 'views') navigateHref(`/views?kind=${TICKETS}`, 'tickets');
  }

  // "/" puts the cursor in the search box (not while typing somewhere else)
  $effect(() => {
    if (!tickets) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
      if (!searchBox) return;
      e.preventDefault();
      searchBox.focus();
    };
    addEventListener('keydown', onKey);
    return () => removeEventListener('keydown', onKey);
  });

  /** New: the form in the right pane on a wide window, the sheet on a phone. */
  function startNew() {
    createdNote = '';
    if (narrow) {
      creating = true;
      return;
    }
    if (composing) return;
    composeFrom = openId;
    composing = true;
    // from an open ticket (/i/FT-n) back to the list's own address, with new=1: Cancel steps back to it
    if (route.view !== 'views') navigateHref(`/views?${query || `kind=${TICKETS}&new=1`}`, 'tickets');
  }

  /** Cancel in the pane (already confirmed when something was typed): the ticket shown before, or the empty pane. */
  function cancelNew() {
    composing = false;
    formDirty = false;
    const from = composeFrom;
    composeFrom = null;
    if (from && route.view === 'views') history.back();
  }

  // a ticket opened while the form was up (a row, Back) ends the form
  $effect(() => {
    if (!openId) return;
    composing = false;
    composeFrom = null;
    formDirty = false;
  });

  // a phone (or a window made narrow) with new=1 gets the sheet instead, but never
  // once something is typed: the pane's form stays then (FT-1522). Before the DOM
  // updates, so a phone never draws the pane's form first.
  $effect.pre(() => {
    if (!composing || !narrow || untrack(() => formDirty)) return;
    composing = false;
    composeFrom = null;
    creating = true;
  });

  /** A row clicked while the pane's form holds something: ask before it is lost. */
  function guardRow(e: MouseEvent) {
    if (!composing || !formDirty) return;
    if (!(e.target instanceof Element) || !e.target.closest('a[data-ticket], a[data-epic]')) return;
    if (confirm(leaveQuestion(maybeMade))) {
      formDirty = false;
      return;
    }
    e.preventDefault();
    e.stopPropagation();
  }

  /** The Categories link: ask before a ticket being typed is lost. */
  function guardLeave(e: MouseEvent) {
    if (composing && formDirty && !confirm(leaveQuestion(maybeMade))) {
      e.preventDefault();
      return;
    }
    linkClick(e, 'categories');
  }

  /** Show a ticket's row (an epic's heading in the List): open its group and scroll it into view. */
  async function reveal(id: string) {
    const g = tGroups.find((x) => x.rows.some((r) => r.id === id));
    if (g) collapsed.delete(g.key);
    await tick();
    document.querySelector(`[data-ticket="${id}"], [data-epic="${id}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  function created(id: string) {
    creating = false;
    const fromPane = composing;
    composing = false;
    composeFrom = null;
    formDirty = false;
    if (id) {
      // the form's step becomes the plain list (no new=1), and the new ticket opens beside it
      if (fromPane && route.view === 'views') history.replaceState(history.state, '', `${location.pathname}?${query}`);
      navigateHref(ticketHref(id));
      void syncIndex().then(() => reveal(id));
    } else {
      void syncIndex();
      createdNote = 'Created. It shows in the list once this device has synced.';
    }
  }

  // ---- the resizable split (FT-669) ----

  /** The list's width as drawn: the kept width, held to this window. */
  const listW = $derived(clampList(listWidth, splitWidth));
  const listHi = $derived(splitWidth > 0 ? listMax(splitWidth) : listW);

  function setList(w: number) {
    listWidth = clampList(w, splitWidth);
    saveListWidth(listWidth);
  }

  function dragStart(e: PointerEvent) {
    if (e.button !== 0) return;
    // no text selection, and every move comes here even off the line
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    el.focus();
    drag = { x: e.clientX, w: listW };
  }

  function dragMove(e: PointerEvent) {
    if (!drag) return;
    listWidth = clampList(drag.w + e.clientX - drag.x, splitWidth);
  }

  function dragEnd() {
    if (!drag) return;
    drag = null;
    saveListWidth(listWidth);
  }

  /** Arrow keys move the line (Shift: further), Home and End to the limits. */
  function splitKey(e: KeyboardEvent) {
    const step = e.shiftKey ? 64 : 16;
    const to =
      e.key === 'ArrowLeft' ? listW - step : e.key === 'ArrowRight' ? listW + step : e.key === 'Home' ? LIST_MIN : e.key === 'End' ? listHi : null;
    if (to === null) return;
    e.preventDefault();
    setList(to);
  }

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
      for (const k of ['lane', 'type', 'status', 'priority', 'category']) if (filters[k]) p.set(k, filters[k]!);
      if (layout !== 'list') p.set('layout', layout);
      if (layout === 'table' && (tSort.column !== DEFAULT_SORT.column || tSort.dir !== DEFAULT_SORT.dir)) {
        p.set('sort', tSort.column);
        p.set('dir', tSort.dir);
      }
      if (layout === 'timeline' && tlBy === 'updated') p.set('by', 'updated');
      // the New ticket form in the pane (FT-670): a reload keeps it
      if (composing && split) p.set('new', '1');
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
    // a ticket open beside the list owns the address (/i/FT-n); the list's own comes back with Back
    if (phase !== 'ready' || query === '' || route.view !== 'views') return;
    // keep the history step's state: it names the menu entry that opened it
    history.replaceState(history.state, '', `${location.pathname}?${query}`);
  });

  $effect(() => {
    if (phase !== 'ready' || query === '' || route.view !== 'item' || !route.id) return;
    history.replaceState({ ...history.state, list: query }, '', location.href);
  });

  /** Put a saved view's choices back. */
  function restore(qs: string) {
    toList();
    const p = new URLSearchParams(qs);
    kindName = p.get('kind') ?? '';
    viewId = p.get('view') ?? '';
    q = p.get('q') ?? '';
    month = validMonth(p.get('month') ?? '') ?? '';
    filters = Object.fromEntries([...p.entries()].filter(([k]) => !RESERVED.has(k)));
    sortOver = p.get('sort') ? { column: p.get('sort') ?? '', dir: p.get('dir') === 'desc' ? 'desc' : 'asc' } : null;
    smartId = p.get('smart') ?? '';
    const l = p.get('layout') ?? '';
    if (kindName === TICKETS && viewId === '') {
      layout = isLayout(l) ? l : 'list';
      tSort = sortOver && isTableColumn(sortOver.column) ? { column: sortOver.column, dir: sortOver.dir } : DEFAULT_SORT;
      tlBy = p.get('by') === 'updated' ? 'updated' : 'due';
      more = false;
      sheetOpen = false;
    }
    picked.clear();
  }

  function pickSmart(id: string) {
    toList();
    sheetOpen = false;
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
    // the last move is not read back yet: this row's status and version are old
    if (moving.has(item.id)) return;
    if (!editable(item)) {
      moveError = `${item.id} can't be edited: it has no version. Nothing was written.`;
      return;
    }
    if (needsItsPage(item, status)) {
      moveError = `${item.id} is a question: answer it or drop it on its own page. Nothing was written.`;
      return;
    }
    // closing or reopening is asked first: a drop or one key in the list is easy to do by mistake
    const how = statusMove(item, status);
    const verb = { close: 'Close', reopen: 'Reopen', recut: 'Change closed', update: '' }[how];
    if (verb && !confirm(`${verb} 1 ticket (${item.id}) ${how === 'recut' ? 'to' : 'as'} ${statusWord(status)}?`)) return;
    moving.add(item.id);
    moveError = '';
    const why = `move ${item.id} to ${status} on the board`;
    try {
      const p = await plan(statusOps(item, status), why);
      await apply(p.planId, why);
      await refresh();
    } catch (e) {
      moveError = explain(e);
      // it may have moved: show what the server has
      if (e instanceof Unconfirmed) await refresh();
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
    toList();
    sheetOpen = false;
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

  /** Clear the words, filters and lane of the Tickets list, the Hide FlynnOS switch too. */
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

  const syncedClock = $derived.by(() => {
    if (localIndex.state === 'offline') return 'Offline';
    if (localIndex.syncedAt === null) return localIndex.state === 'syncing' ? 'Syncing' : 'Not synced yet';
    return `Synced ${clockText(localIndex.syncedAt)}`;
  });

  const synced = $derived.by(() => {
    if (localIndex.state === 'offline') return 'Offline: showing the copy on this device';
    if (localIndex.syncedAt === null) return localIndex.state === 'syncing' ? 'Syncing' : 'Not synced yet';
    return `Synced ${day(localIndex.syncedAt)}`;
  });

  const label = $derived(
    smartOn ? `${smartLabel}, table` : kind ? `${kind.label}, ${board ? 'board' : (view?.label.toLowerCase() ?? '')}` : 'Items',
  );
</script>

{#if ticketsAsked}
  {@render ticketsScreen()}
{:else}
<div class="page">
  <div class="titlebar">
    <h1>Views</h1>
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
</div>
{/if}

{#if creating}
  <NewTicket open={creating} items={tickets ? items : []} labels={allAreaWords} onclose={() => (creating = false)} oncreated={created} />
{/if}

{#snippet ticketsScreen()}
  <div class="tickets" class:split class:full class:solo={composing && narrow} class:dragging={drag !== null} data-tickets bind:clientWidth={splitWidth} style:--list-w={split ? `${listW}px` : undefined}>
    <!-- the capture only guards a row click while the pane's form holds something (FT-670) -->
    <section class="list" id="tickets-list" aria-labelledby="tickets-h" data-ticket-list onclickcapture={guardRow}>
      <div class="lhead">
        <h1 id="tickets-h">Tickets</h1>
        {#if tickets}<span class="count" data-tickets-count aria-label={`${tRows.length} shown`}>{tRows.length}</span>{/if}
        <label class="search">
          <span class="glyph" aria-hidden="true">⌕</span>
          <input
            bind:this={searchBox}
            type="search"
            bind:value={q}
            aria-label="Search tickets"
            placeholder="Search"
            autocomplete="off"
          />
          <kbd aria-hidden="true">/</kbd>
        </label>
        {#if !narrow}
          <button
            class="btn btn-primary new"
            type="button"
            aria-label="New ticket"
            data-new-ticket-open
            onclick={startNew}><span aria-hidden="true">＋</span> New</button
          >
        {/if}
      </div>

      {#if phase === 'loading'}
        <p class="note pad" role="status">Loading the tickets</p>
      {:else if !tickets}
        <div class="pad">
          <Empty title="Nothing to show yet" why="The server sent no views and this device holds no tickets to list. It fills when the server answers." />
          <button class="btn" type="button" onclick={() => void load()}>Try again</button>
        </div>
      {:else}
        {#if source === 'saved'}
          <p class="note pad" role="status" data-views-source="saved">The server did not answer, so these are the views last saved on this device.</p>
        {:else if source === 'basic'}
          <p class="note pad" role="status" data-views-source="basic">The server sent no views, so these are plain ones made from the items on this device.</p>
        {/if}
        <div class="lanes" role="group" aria-label="Lanes" data-lanes>
          <button class="lane" type="button" aria-pressed={lane === ''} data-lane="all" onclick={() => setLane('')}>All <b>{tBase.length}</b></button>
          {#each LANES as l (l.id)}
            {#if l.id === 'needs'}
              <button
                class="lane need"
                type="button"
                aria-pressed={lane === 'needs'}
                data-lane="needs"
                disabled={!needsKnown}
                title={needsKnown ? undefined : 'The server does not say yet which tickets need you'}
                onclick={() => setLane(lane === 'needs' ? '' : 'needs')}
                ><span aria-hidden="true">●</span> {l.label}{#if needsKnown}&nbsp;<b>{laneCounts.needs}</b>{/if}</button
              >
            {:else}
              <button class="lane" type="button" aria-pressed={lane === l.id} data-lane={l.id} onclick={() => setLane(lane === l.id ? '' : l.id)}
                >{l.label} <b>{laneCounts[l.id]}</b></button
              >
            {/if}
          {/each}
        </div>

        {#if narrow}
          <!-- a phone: one Filters chip (the sheet holds the rest) and the switch (FT-659) -->
          <div class="filters" data-tickets-controls>
            <button
              class="chip"
              class:set={setCount > 0}
              type="button"
              aria-haspopup="dialog"
              aria-expanded={sheetOpen}
              data-filters-open
              onclick={() => (sheetOpen = true)}>Filters{#if setCount > 0}&nbsp;<b>· {setCount}</b>{/if}</button
            >
            {@render hideSwitch()}
          </div>
        {:else}
          <div class="filters" data-tickets-controls>
            <label class="chip" class:set={tFilter.status !== ALL}>
              <span>Status</span>
              <select aria-label="Status" value={tFilter.status} onchange={(e) => setFilter('status', e.currentTarget.value)}>
                {#each statusChoices as [v, text] (v)}
                  <option value={v}>{text}</option>
                {/each}
              </select>
              <span class="caret" aria-hidden="true">▾</span>
            </label>
            <label class="chip" class:set={tFilter.priority !== ''}>
              <span>Priority</span>
              <select aria-label="Priority" value={tFilter.priority} onchange={(e) => setFilter('priority', e.currentTarget.value)}>
                <option value="">All</option>
                {#each PRIORITIES as v (v)}
                  <option value={v}>{v}</option>
                {/each}
              </select>
              <span class="caret" aria-hidden="true">▾</span>
            </label>
            <label class="chip" class:set={tFilter.kind !== ''}>
              <span>Kind</span>
              {#if tFilter.kind !== ''}<KindIcon kind={tFilter.kind} decorative />{/if}
              <select aria-label="Kind" value={tFilter.kind} onchange={(e) => setFilter('type', e.currentTarget.value)}>
                <option value="">All</option>
                {#each kindChoices as v (v)}
                  <option value={v}>{kindWord(v)}</option>
                {/each}
              </select>
              <span class="caret" aria-hidden="true">▾</span>
            </label>
            <label class="chip" class:set={tFilter.category !== ''}>
              <span>Area</span>
              <select aria-label="Area" value={tFilter.category} onchange={(e) => setFilter('category', e.currentTarget.value)}>
                <option value="">All</option>
                {#each areaChoices as g (g.top)}
                  {#if g.codes.length > 1}
                    <optgroup label={g.label}>
                      {#each g.codes as v (v)}
                        <option value={v}>{areaWords.get(v) ?? v}</option>
                      {/each}
                    </optgroup>
                  {:else}
                    <option value={g.codes[0]}>{areaWords.get(g.codes[0]!) ?? g.codes[0]}</option>
                  {/if}
                {/each}
              </select>
              <span class="caret" aria-hidden="true">▾</span>
            </label>
            {@render hideSwitch()}
            <span class="morewrap" bind:this={moreWrap}>
              <button
                bind:this={moreBtn}
                class="chip"
                type="button"
                data-tickets-more-open
                aria-expanded={more}
                aria-controls="tickets-more"
                onclick={() => (more = !more)}
                >{#if layout !== 'list'}<span class="laynow">{LAYOUTS.find((l) => l.id === layout)?.label}</span> · {/if}More<span class="caret" aria-hidden="true">▾</span></button
              >
              {#if more}
                <div class="pop" id="tickets-more" role="region" aria-label="More" data-tickets-more>{@render moreBody()}</div>
              {/if}
            </span>
          </div>
        {/if}

        {#if createdNote}<p class="note pad" role="status" data-created-note>{createdNote}</p>{/if}
        {#if moveError}<p class="note pad bad" role="alert" data-move-error>{moveError}</p>{/if}

        <div class="rows lay-{layout}" data-ticket-rows data-layout={layout}>
          {#if taskItems.length === 0}
            <Empty
              title="No tickets here"
              why={localIndex.state === 'ok' ? 'The copy on this device holds no tickets.' : 'The copy on this device holds none yet. It fills from the server when you are online.'}
            />
          {:else if tRows.length === 0}
            <Empty title="Nothing matches" why={`No ticket fits the words and filters above${hideFlynnos ? ' (FlynnOS tickets are hidden)' : ''}.`} />
            {#if tNarrowed}<div><button class="btn" type="button" onclick={clearTickets}>Clear the filters</button></div>{/if}
          {:else if layout === 'table'}
            <TicketTable rows={tSorted} sort={tSort} onsort={sortTable} {epicTitle} {openId} fill={split} {today} />
          {:else if layout === 'timeline'}
            <TicketTimeline rows={tRows} {today} by={tlBy} onby={(b) => (tlBy = b)} {openId} />
          {:else if layout === 'board'}
            <TicketBoard columns={boardCols} rows={tRows} onmove={moveTicket} {moving} {openId} />
          {:else}
            {#if needRows.length > 0}
              <section class="group need" aria-label={`Needs you, ${needRows.length} ${needRows.length === 1 ? 'ticket' : 'tickets'}`}>
                <div class="ghead" data-group="needs">
                  <span aria-hidden="true">●</span>
                  <span class="gname">Needs you</span>
                  <span class="n">{needRows.length}</span>
                </div>
                {#each needRows as i (i.id)}{@render ticketRow(i)}{/each}
              </section>
            {/if}
            {#each tGroups as g (g.key)}
              {@const open = !collapsed.has(g.key)}
              {@const count = `${g.label}, ${g.rows.length} ${g.rows.length === 1 ? 'ticket' : 'tickets'}`}
              <section class="group" class:noepic={g.key === ''}>
                {#if g.key === '' || g.key === EPICS_KEY}
                  <button class="ghead" type="button" aria-expanded={open} aria-label={count} data-group={g.key || 'none'} onclick={() => toggleGroup(g.key)}>
                    {@render chevron(open)}
                    <span class="gname">{g.title}</span>
                    <span class="n">{g.rows.length}</span>
                  </button>
                {:else}
                  <!-- two controls side by side: the number opens the epic; the button's hit area is the rest of the heading (FT-689) -->
                  {@const epic = byId.get(g.key)}
                  <div class="ghead split2" class:sel={openId === g.key} data-group={g.key}>
                    <button class="fold" type="button" aria-expanded={open} aria-label={count} title={epic && isBlocked(epic) ? blockedText(epic.blockedBy, epic.otherBlockers) : undefined} onclick={() => toggleGroup(g.key)}
                      >{@render chevron(open)}<span class="gname">{g.title}</span></button
                    >
                    <a
                      class="gopen"
                      href={ticketHref(g.key)}
                      data-epic={g.key}
                      title="Open this epic"
                      aria-label={`${g.key}, open this epic: ${g.title}`}
                      aria-current={openId === g.key ? 'true' : undefined}
                      onclick={(e) => openItem(e, g.key)}
                    >
                      <span class="gnum">{g.key}</span>
                    </a>
                    {#if epic?.parent}<span class="gid">in {epic.parent}</span>{/if}
                    {#if epic && needsYou(epic) === true}<span class="gneed">needs you</span>{/if}
                    {#if epic && isBlocked(epic)}<span class="gblk"><BlockedMark by={epic.blockedBy} other={epic.otherBlockers} /></span>{/if}
                    <span class="n" aria-hidden="true">{g.rows.length}</span>
                  </div>
                {/if}
                {#if open}
                  {#each g.rows as i (i.id)}{@render ticketRow(i)}{/each}
                  {#if g.rows.length === 0}
                    <p class="gempty" data-group-empty={g.key}>{emptyGroupText(childrenOf.get(g.key) ?? [], needRows.filter((i) => i.parent === g.key).length)}</p>
                  {/if}
                {/if}
              </section>
            {/each}
          {/if}
        </div>
        <p class="lfoot" role="status" data-views-footer>
          <span>{tRows.length} of {taskItems.length} shown{hideFlynnos ? ' · FlynnOS hidden' : ''}</span>
          <span>{syncedClock}</span>
        </p>
      {/if}
    </section>

    {#if narrow && tickets}
      {#if !composing}
        <button
          class="fab"
          type="button"
          aria-label="New ticket"
          data-new-ticket-open
          onclick={startNew}><span aria-hidden="true">＋</span></button
        >
      {/if}
      <Sheet open={sheetOpen} title="Filters" onclose={() => (sheetOpen = false)}>
        {#if sheetOpen}{@render filterSheet()}{/if}
      </Sheet>
    {/if}

    {#if split && !full}
      <!-- the line between the list and the pane drags, and moves with the arrow keys (FT-669):
           a focusable separator is a widget in WAI-ARIA (the window splitter pattern), which the lint does not know -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
      <div
        class="splitter"
        role="separator"
        tabindex="0"
        aria-orientation="vertical"
        aria-label="Resize the ticket list"
        aria-controls="tickets-list"
        aria-valuenow={listW}
        aria-valuemin={LIST_MIN}
        aria-valuemax={listHi}
        title="Drag to resize, double-click to reset"
        data-split-handle
        onpointerdown={dragStart}
        onpointermove={dragMove}
        onpointerup={dragEnd}
        onpointercancel={dragEnd}
        onlostpointercapture={dragEnd}
        ondblclick={() => setList(LIST_DEFAULT)}
        onkeydown={splitKey}
      >
        <span class="grip" aria-hidden="true"></span>
      </div>
    {/if}
    <!-- one block for both widths, so narrowing never makes a second form (FT-1522) -->
    {#if (split && !full) || composing}
      <section class="detail" aria-label={composing && !openId ? 'New ticket' : 'Open ticket'} data-ticket-pane>
        {#if composing && !openId}
          <TicketForm pane items={tickets ? items : []} labels={allAreaWords} bind:dirty={formDirty} bind:maybeMade oncancel={cancelNew} oncreated={created} />
        {:else if openId}
          <Item />
        {:else}
          <p class="note pick-one" data-ticket-pick>Pick a ticket on the left to open it here.</p>
        {/if}
      </section>
    {/if}
  </div>
{/snippet}

{#snippet hideSwitch()}
  <label class="tog">
    <span>Hide FlynnOS</span>
    <input class="sw" type="checkbox" role="switch" checked={hideFlynnos} onchange={(e) => setHide(e.currentTarget.checked)} />
  </label>
{/snippet}

{#snippet moreBody()}
  <p class="mh" id="tickets-layout-h">Layout</p>
  <div class="mlist" role="radiogroup" aria-labelledby="tickets-layout-h" data-layouts>
    {#each LAYOUTS as l (l.id)}
      <button class="mitem" type="button" role="radio" aria-checked={layout === l.id} data-layout-id={l.id} onclick={() => setLayout(l.id)}>
        <span class="tick" aria-hidden="true">{layout === l.id ? '✓' : ''}</span>{l.label}
      </button>
    {/each}
  </div>
  {#if ticketSmart.length > 0}
    <p class="mh" id="tickets-smart-h">Smart filters</p>
    <div class="mlist" role="group" aria-labelledby="tickets-smart-h" data-smart>
      {#each ticketSmart as d (d.id)}
        <button class="mitem" type="button" data-smart-id={d.id} onclick={() => pickSmart(d.id)}><span class="tick" aria-hidden="true"></span>{d.label}</button>
      {/each}
    </div>
  {/if}
  <a class="mitem" href={hrefFor('categories')} data-categories-link onclick={guardLeave}><span class="tick" aria-hidden="true"></span>Categories</a>
  <div class="msaved"><SavedViews {query} onopen={restore} /></div>
{/snippet}

{#snippet chipGroup(name: string, key: string, value: string, opts: [string, string][], icons = false)}
  <div class="fgroup">
    <h3 id={`fs-${key}`}>{name}</h3>
    <div class="fchips" role="group" aria-labelledby={`fs-${key}`} data-filter-group={key}>
      {#each opts as [v, text] (v)}
        <button class="fchip" type="button" aria-pressed={value === v} onclick={() => setFilter(key, v)}
          >{#if icons && v !== ''}<KindIcon kind={v} decorative />{/if}{text}</button
        >
      {/each}
    </div>
  </div>
{/snippet}

{#snippet filterSheet()}
  <div class="fsheet" data-filter-sheet>
    {@render chipGroup('Status', 'status', tFilter.status, statusChoices)}
    {@render chipGroup('Priority', 'priority', tFilter.priority, [['', 'All'], ...PRIORITIES.map((v): [string, string] => [v, v])])}
    {@render chipGroup('Kind', 'type', tFilter.kind, [['', 'All'], ...kindChoices.map((v): [string, string] => [v, kindWord(v)])], true)}
    {@render chipGroup('Area', 'category', tFilter.category, [
      ['', 'All'],
      ...areaChoices.flatMap((g) => g.codes.map((v): [string, string] => [v, areaWords.get(v) ?? v])),
    ])}
    <div class="fline">{@render hideSwitch()}</div>
    <details class="fmore">
      <summary>More: layout, smart filters, saved views</summary>
      <div class="more">{@render moreBody()}</div>
    </details>
    <div class="ffoot">
      <button class="btn" type="button" data-filters-clear onclick={clearSheet}>Clear</button>
      <button class="btn btn-primary" type="button" data-filters-show onclick={() => (sheetOpen = false)}
        >Show {tRows.length} {tRows.length === 1 ? 'ticket' : 'tickets'}</button
      >
    </div>
  </div>
{/snippet}

{#snippet chevron(open: boolean)}
  <!-- a drawn chevron (a font's ▾ could show as a dot): points down when open, right when folded -->
  <svg class="chev" class:shut={!open} viewBox="0 0 12 12" aria-hidden="true" focusable="false"
    ><path d="M3 4.5 6 7.5 9 4.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg
  >
{/snippet}

{#snippet ticketRow(i: IndexItem)}
  {@const group = statusGroup(i.kind, i.status)}
  {@const due = dueOf(i)}
  {@const waits = waitingOf(i)}
  <a
    class="row"
    class:sel={openId === i.id}
    href={ticketHref(i.id)}
    data-ticket={i.id}
    aria-current={openId === i.id ? 'true' : undefined}
    onclick={(e) => openItem(e, i.id)}
  >
    <span class="id">{i.id}</span>
    <span class="t">{i.title || '(untitled)'}</span>
    <span class="meta">
      {#if i.status}<span class="st g-{group ?? 'none'}" data-status-group={group ?? 'none'}>{statusWord(i.status)}</span>{/if}
      <BlockedMark by={i.blockedBy} other={i.otherBlockers} />
      <KindIcon kind={i.kind} />
      {#if areaOf(i)}<span class="km">{areaOf(i)}</span>{/if}
      {#if waits && waits.trim() !== 'owner'}<span class="on">on: {waitingText(waits)}</span>{/if}
      {#if i.createdBy}<span class="by" data-by={i.createdBy}>by {i.createdBy === 'flynn' ? 'Flynn' : i.createdBy}</span>{/if}
    </span>
    <span class="end">
      {#if i.priority && i.priority !== 'none'}<span class="pr p-{i.priority}">{i.priority}</span>{/if}
      {#if due}<span class="due" class:soon={group !== 'done' && group !== 'canceled' && dueSoon(due, today)} data-due={due}
          >due {dueText(due)}</span
        >{/if}
    </span>
  </a>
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

  /* ---- the Tickets list (FT-655) and the split view (FT-656) ---- */

  .tickets {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
  }

  /* wide: the list on the left, the open ticket on the right, the panes scroll on their own */
  .tickets.split {
    /* the list's width is the dragged one (FT-669), held to its limits by the script; the line is its own 1 px column */
    grid-template-columns: var(--list-w, 480px) 1px minmax(0, 1fr);
    /* edge to edge under the top bar, as in the mockup: the shell's padding is taken back */
    margin: calc(-1 * var(--sp-5)) calc(-1 * var(--sp-6)) calc(-1 * var(--sp-6));
    height: calc(100dvh - var(--safe-t) - var(--top-h));
    min-height: 480px;
    overflow: hidden;
  }

  /* a wide layout with no ticket open: no line and no pane, the list has it all (FT-1676) */
  .tickets.split.full {
    grid-template-columns: minmax(0, 1fr);
  }

  .list {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }

  /* the line between the list and the pane (FT-669): 1 px drawn, a wider hit area, a grip on hover */
  .splitter {
    position: relative;
    z-index: 2;
    background: var(--line);
    cursor: col-resize;
    touch-action: none;
    outline: none;
  }

  .splitter::after {
    content: '';
    position: absolute;
    inset: 0 -5px;
  }

  .grip {
    position: absolute;
    top: 50%;
    left: 50%;
    width: 6px;
    height: 36px;
    transform: translate(-50%, -50%);
    border-radius: 999px;
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    opacity: 0;
    transition: opacity var(--t-fast) var(--ease);
    pointer-events: none;
  }

  .splitter:hover,
  .splitter:focus-visible,
  .dragging .splitter {
    background: var(--live);
  }

  .splitter:hover .grip,
  .splitter:focus-visible .grip,
  .dragging .grip {
    opacity: 1;
    border-color: var(--live);
  }

  .splitter:focus-visible .grip {
    outline: 2px solid var(--live);
    outline-offset: 2px;
  }

  /* while dragging: no text selection, and the resize cursor wherever the pointer is */
  .tickets.dragging,
  .tickets.dragging :global(*) {
    user-select: none;
    -webkit-user-select: none;
    cursor: col-resize;
  }

  /* a touch screen: a finger-wide hit area */
  @media (pointer: coarse) {
    .splitter::after {
      inset: 0 -22px;
    }

    .grip {
      opacity: 1;
    }
  }

  /* the ticket page (views/Item.svelte) fills the pane, scrolls inside it and pins its comment box */
  .detail {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    padding: 18px 28px 0;
  }

  /* narrowed while a ticket was being typed: the form has the screen (FT-1522) */
  .tickets.solo .list {
    display: none;
  }

  .tickets.solo .detail {
    overflow: visible;
    padding: 0;
  }

  .pick-one {
    padding: var(--sp-5) 0;
  }

  .pad {
    padding: 0 var(--sp-4) var(--sp-3);
  }

  .lhead {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--sp-2) 10px;
    padding: var(--sp-4) var(--sp-4) 10px;
  }

  .lhead h1 {
    margin: 0;
    font-size: var(--fs-l);
  }

  .count {
    color: var(--text-dim);
    font: var(--fs-xs) var(--font-mono);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 1px 8px;
  }

  .search {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 230px;
    max-width: 100%;
    height: 34px;
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    padding: 0 10px;
    color: var(--text-faint);
    font-size: var(--fs-s);
  }

  .search:focus-within {
    border-color: var(--live);
  }

  .search input[type='search'] {
    flex: 1;
    min-width: 0;
    min-height: 0;
    height: 100%;
    padding: 0;
    border: 0;
    background: transparent;
    font-size: var(--fs-s);
    outline: none;
  }

  .search kbd {
    font: var(--fs-xs) var(--font-mono);
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 0 5px;
  }

  .new {
    height: 34px;
    min-height: 34px;
    padding: 0 var(--sp-3);
    white-space: nowrap;
  }

  /* desktop: the pills wrap to a second line rather than cut the last one off (FT-674) */
  .lanes {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 0 var(--sp-4) 10px;
  }

  .lane {
    flex: none;
    min-height: 28px;
    display: flex;
    align-items: center;
    gap: 6px;
    border: 1px solid var(--line);
    border-radius: 999px;
    padding: 4px 11px;
    background: transparent;
    color: var(--text-dim);
    font-size: var(--fs-xs);
    white-space: nowrap;
    cursor: pointer;
  }

  .lane b {
    font: 600 var(--fs-xs) var(--font-mono);
    color: var(--text-faint);
  }

  .lane[aria-pressed='true'] {
    background: var(--live-soft);
    border-color: var(--live);
    color: var(--live);
  }

  .lane[aria-pressed='true'] b {
    color: var(--live);
  }

  .lane.need {
    color: var(--needs);
    border-color: color-mix(in srgb, var(--needs) 40%, transparent);
  }

  .lane.need b {
    color: var(--needs);
  }

  .lane.need[aria-pressed='true'] {
    background: var(--needs-soft);
    border-color: var(--needs);
  }

  .lane:disabled {
    cursor: default;
    opacity: 0.6;
  }

  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    padding: 0 var(--sp-4) var(--sp-3);
    border-bottom: 1px solid var(--line);
  }

  .chip {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 28px;
    padding: 0 9px;
    border: 1px solid var(--line);
    border-radius: 7px;
    background: var(--ink-2);
    color: var(--text-dim);
    font-size: var(--fs-xs);
    white-space: nowrap;
    cursor: pointer;
  }

  .chip.set {
    border-color: color-mix(in srgb, var(--live) 45%, transparent);
  }

  .chip select {
    appearance: none;
    /* as wide as the value shown, not the longest choice (where the browser can) */
    field-sizing: content;
    min-height: 0;
    height: 100%;
    padding: 0 12px 0 0;
    margin-right: -12px;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: var(--fs-xs);
    font-weight: 500;
    cursor: pointer;
  }

  .chip.set select {
    color: var(--live);
  }

  .chip select option {
    background: var(--ink-2);
    color: var(--text);
  }

  .caret {
    pointer-events: none;
    font-size: 0.65rem;
    color: var(--text-faint);
  }

  .tog {
    margin-left: auto;
    min-height: 28px;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-xs);
    color: var(--text-dim);
    white-space: nowrap;
    cursor: pointer;
  }

  .sw {
    appearance: none;
    position: relative;
    width: 30px;
    height: 17px;
    margin: 0;
    border-radius: 9px;
    background: var(--line-strong);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease);
  }

  .sw::after {
    content: '';
    position: absolute;
    top: 2px;
    left: 2px;
    width: 13px;
    height: 13px;
    border-radius: 50%;
    background: var(--text-dim);
    transition: left var(--t-fast) var(--ease);
  }

  .sw:checked {
    background: var(--live);
  }

  .sw:checked::after {
    left: 15px;
    background: var(--on-live);
  }

  .more {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding: var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }

  .more .btn {
    min-height: 44px;
  }

  /* the More menu (FT-668): a compact pop-over under its chip, the layouts ticked as a radio group */
  .morewrap {
    position: relative;
  }

  .laynow {
    color: var(--live);
    font-weight: 500;
  }

  .pop {
    position: absolute;
    z-index: 20;
    top: calc(100% + 4px);
    right: 0;
    width: 16rem;
    max-width: calc(100vw - 2 * var(--sp-4));
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 6px;
    border: 1px solid var(--line-strong);
    border-radius: 10px;
    background: var(--glass-solid, var(--ink-2));
    box-shadow: 0 10px 28px rgb(0 0 0 / 0.4);
  }

  .mh {
    margin: 6px 8px 2px;
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .mlist {
    display: flex;
    flex-direction: column;
  }

  .mitem {
    display: flex;
    align-items: center;
    gap: 6px;
    min-height: 30px;
    padding: 0 8px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    font-size: var(--fs-s);
    text-align: left;
    cursor: pointer;
  }

  .mitem:hover,
  .mitem:focus-visible {
    background: color-mix(in srgb, var(--text) 7%, transparent);
  }

  .mitem[aria-checked='true'] {
    color: var(--live);
  }

  .tick {
    width: 1rem;
    flex: none;
    text-align: center;
    color: var(--live);
  }

  .msaved {
    margin-top: 4px;
    padding: 6px 4px 0;
    border-top: 1px solid var(--line);
  }

  /* the table is its own scroller in the split (its header sticks) */
  .split .rows.lay-table {
    overflow: hidden;
  }

  .rows {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 10px var(--sp-3);
    min-height: 0;
  }

  .split .rows {
    flex: 1;
    overflow-y: auto;
  }

  .group {
    flex: none;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: color-mix(in srgb, var(--ink-2) 92%, transparent);
    overflow: hidden;
  }

  .ghead {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 100%;
    padding: 9px var(--sp-3);
    border: 0;
    /* an epic's heading is tinted so the groups stand out (FT-655, owner's request) */
    background: var(--live-soft);
    color: color-mix(in srgb, var(--live) 45%, var(--text));
    font-size: var(--fs-s);
    font-weight: 600;
    text-align: left;
    cursor: pointer;
  }

  /* an epic's heading holds two controls, each as tall as the heading (FT-689) */
  .ghead.split2 {
    position: relative;
    isolation: isolate;
    align-items: stretch;
    gap: 0;
    padding: 0 var(--sp-3) 0 0;
    cursor: default;
  }

  .fold {
    flex: 0 1 auto;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    padding: 9px 0 9px var(--sp-3);
    border: 0;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  /* a click anywhere on the heading folds it: the button's hit area fills the heading, under the number's link */
  .fold::after {
    content: '';
    position: absolute;
    inset: 0;
    /* over the count too (its opacity lifts it) */
    z-index: 1;
  }

  .fold:hover::after {
    background: color-mix(in srgb, var(--text) 4%, transparent);
  }

  .gopen {
    position: relative;
    z-index: 2;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0 var(--sp-2);
    color: var(--live);
    text-decoration: none;
  }

  .gnum {
    font: 500 var(--fs-xs) var(--font-mono);
    border: 1px solid color-mix(in srgb, var(--live) 45%, transparent);
    border-radius: 5px;
    padding: 0 6px;
  }

  .gopen:hover .gnum {
    text-decoration: underline;
    background: var(--live-soft);
  }

  /* the card clips what is outside it, so the focus ring sits inside */
  .fold:focus-visible,
  .gopen:focus-visible {
    outline-offset: -2px;
  }

  .split2 .n,
  .split2 .gid,
  .gblk,
  .gneed {
    align-self: center;
  }

  .gneed {
    flex: none;
    margin: 0 var(--sp-2);
    font: 500 var(--fs-xs) var(--font-mono);
    color: var(--needs);
    border: 1px solid color-mix(in srgb, var(--needs) 45%, transparent);
    border-radius: 5px;
    padding: 0 6px;
  }

  .gblk {
    flex: none;
    display: flex;
    margin-right: var(--sp-2);
  }

  .gempty {
    margin: 0;
    padding: 8px var(--sp-3);
    border-top: 1px solid var(--line);
    font-size: var(--fs-xs);
    color: var(--text-dim);
  }

  .group.noepic .ghead {
    background: transparent;
    color: var(--text);
  }

  .group.need {
    border-color: color-mix(in srgb, var(--needs) 40%, transparent);
    background: var(--needs-soft);
  }

  .group.need .ghead {
    background: transparent;
    color: var(--needs);
    cursor: default;
  }

  .chev {
    flex: none;
    width: 0.9rem;
    height: 0.9rem;
    opacity: 0.8;
    transition: transform var(--t-fast) var(--ease);
  }

  .chev.shut {
    transform: rotate(-90deg);
  }

  @media (prefers-reduced-motion: reduce) {
    .chev {
      transition: none;
    }
  }

  .gname {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .gid {
    flex: none;
    font: 400 var(--fs-xs) var(--font-mono);
    color: var(--text-faint);
  }

  .n {
    flex: none;
    margin-left: auto;
    font: 400 var(--fs-xs) var(--font-mono);
    color: inherit;
    border: 1px solid currentColor;
    border-radius: 10px;
    padding: 0 7px;
    opacity: 0.85;
  }

  .row {
    position: relative;
    display: grid;
    grid-template-columns: 62px minmax(0, 1fr) auto;
    gap: 2px 10px;
    align-items: center;
    padding: 8px var(--sp-3);
    border-top: 1px solid var(--line);
    color: var(--text);
    text-decoration: none;
  }

  .row:hover {
    background: color-mix(in srgb, var(--text) 4%, transparent);
  }

  .row.sel {
    background: var(--live-soft);
  }

  .ghead.sel::before,
  .row.sel::before {
    content: '';
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    width: 3px;
    background: var(--live);
  }

  .row .id {
    grid-row: 1 / 3;
    font: var(--fs-xs) var(--font-mono);
    color: var(--live);
  }

  .row .t {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-s);
  }

  .row .meta {
    grid-column: 2;
    display: flex;
    gap: var(--sp-2);
    align-items: center;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    font-size: var(--fs-xs);
    color: var(--text-dim);
  }

  .km,
  .on,
  .by {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .on,
  .by {
    color: var(--text-faint);
  }

  .row .end {
    grid-row: 1 / 3;
    grid-column: 3;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 3px;
    font: var(--fs-xs) var(--font-mono);
    color: var(--text-dim);
  }

  /* a status pill, coloured by its group (the kind's own word inside) */
  .st {
    flex: none;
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

  /* a due date is quiet until it is close: amber when overdue or within three days */
  .due {
    color: var(--text-faint);
    font-family: var(--font-mono);
  }

  .due.soon {
    color: var(--needs);
  }

  .lfoot {
    display: flex;
    gap: var(--sp-3);
    margin: 0;
    margin-top: auto;
    padding: var(--sp-2) var(--sp-4);
    border-top: 1px solid var(--line);
    font: var(--fs-xs) var(--font-mono);
    color: var(--text-faint);
  }

  .lfoot span:last-child {
    margin-left: auto;
  }

  /* narrower than the split, or a touch screen: every control is a 44 px target */
  @media (max-width: 1099px), (pointer: coarse) {
    .lhead {
      padding: 0 0 10px;
    }

    .lanes,
    .filters {
      padding-left: 0;
      padding-right: 0;
    }

    .rows {
      padding-left: 0;
      padding-right: 0;
    }

    .lfoot {
      padding-left: 0;
      padding-right: 0;
    }

    .search,
    .new,
    .lane,
    .chip,
    .tog,
    .ghead,
    .fold,
    .gopen,
    .row,
    .mitem {
      min-height: 44px;
    }

    .fold,
    .gopen {
      min-width: 44px;
    }

    .search input[type='search'] {
      font-size: 16px;
    }

    .search {
      flex: 1 1 12rem;
      width: auto;
    }

    .tog {
      margin-left: 0;
    }

    /* a phone row: the Filters chip on the left, the switch on the right (FT-659) */
    .filters [data-filters-open] {
      padding: 0 var(--sp-3);
    }

    .filters [data-filters-open] b {
      font-weight: 500;
      color: var(--live);
    }

    .filters [data-filters-open] + .tog {
      margin-left: auto;
    }
  }

  /* room under the last row so the floating New button never covers it (FT-659) */
  @media (max-width: 1099px) {
    .list {
      padding-bottom: calc(56px + var(--sp-5));
    }

    /* phone: one line that scrolls sideways, fading at the right edge to say there is more */
    .lanes {
      flex-wrap: nowrap;
      overflow-x: auto;
      scrollbar-width: none;
      padding-right: 28px;
      mask-image: linear-gradient(to right, #000 calc(100% - 28px), transparent);
    }
  }

  /* the round New button, bottom right above the safe area (phone, FT-659) */
  .fab {
    position: fixed;
    z-index: 10;
    right: calc(var(--sp-4) + env(safe-area-inset-right, 0px));
    bottom: calc(var(--sp-5) + var(--safe-b));
    width: 56px;
    height: 56px;
    display: grid;
    place-items: center;
    padding: 0;
    border: 0;
    border-radius: 16px;
    background: var(--live);
    color: var(--on-live);
    font-size: 28px;
    line-height: 1;
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.45);
    cursor: pointer;
  }

  .fab:focus-visible {
    outline: 2px solid var(--text);
    outline-offset: 3px;
  }

  /* the filters sheet: chip groups, the switch, then Clear and Show pinned at the bottom */
  .fsheet {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .fgroup h3 {
    margin: 0 0 var(--sp-2);
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .fchips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .fchip {
    min-height: 44px;
    padding: 0 var(--sp-4);
    border: 1px solid var(--line);
    border-radius: 999px;
    background: var(--ink-2);
    color: var(--text-dim);
    font-size: var(--fs-s);
    cursor: pointer;
  }

  .fchip {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
  }

  .fchip[aria-pressed='true'] {
    background: var(--live-soft);
    border-color: var(--live);
    color: var(--live);
  }

  .fline {
    display: flex;
    justify-content: space-between;
    border-top: 1px solid var(--line);
    padding-top: var(--sp-2);
  }

  .fline .tog {
    flex: 1;
    justify-content: space-between;
    min-height: 44px;
    margin: 0;
    font-size: var(--fs-m);
    color: var(--text);
  }

  .fmore summary {
    display: flex;
    align-items: center;
    min-height: 44px;
    color: var(--text-dim);
    font-size: var(--fs-s);
    cursor: pointer;
  }

  .ffoot {
    position: sticky;
    bottom: 0;
    display: flex;
    gap: var(--sp-2);
    padding-top: var(--sp-3);
    background: var(--glass-solid);
  }

  .ffoot .btn {
    flex: 1;
    min-height: 44px;
    justify-content: center;
  }

  .ffoot .btn-primary {
    flex: 2;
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
