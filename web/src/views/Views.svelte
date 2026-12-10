<script lang="ts">
  // Views: the items of one kind, as a list or a table, drawn from the
  // registry (GET /api/v1/registry) and the item index kept on this device.
  // The registry says which kinds exist, which views each has (layout,
  // columns, sort, filters) and where an item's page is; nothing here names a
  // kind. Rows are rows of the local index, so a row holds only the id, kind,
  // title, status, tags and last change, and the screen still works offline.
  // The choices live in the URL (kind, view, sort, filters, text) so a link
  // or a reload comes back to the same place.
  import { onMount } from 'svelte';
  import Empty from '../lib/Empty.svelte';
  import VirtualRows from '../lib/VirtualRows.svelte';
  import { day } from '../lib/find';
  import { allItems, localIndex, openIndex, syncIndex, type IndexItem } from '../lib/localIndex.svelte';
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

  const RESERVED = new Set(['kind', 'view', 'sort', 'dir', 'q']);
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
  let filters = $state<Record<string, string>>(Object.fromEntries([...start.entries()].filter(([k]) => !RESERVED.has(k))));
  let sortOver = $state<SortSpec | null>(
    start.get('sort') ? { column: start.get('sort') ?? '', dir: start.get('dir') === 'desc' ? 'desc' : 'asc' } : null,
  );

  let ctl: AbortController | null = null;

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
    return () => ctl?.abort();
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

  const view = $derived.by((): ViewDef | null => {
    if (!kind) return null;
    return kind.views.find((v) => v.id === viewId) ?? defaultView(kind);
  });

  const colOf = (name: string): ColumnDef | undefined => reg?.columns.find((c) => c.name === name);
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
  const active = $derived.by(() => {
    const f: Record<string, string> = {};
    for (const c of filterCols) {
      const v = filters[c.name] ?? '';
      f[c.name] = v !== '' && kind && choices(items, kind.name, c.name).includes(v) ? v : '';
    }
    return f;
  });
  /** Changes when the rows are a different set (not when the index refreshes): the list starts at the top. */
  const resetKey = $derived(`${kind?.name}|${view?.id}|${q}|${JSON.stringify(active)}`);
  const total = $derived(kind ? (counts[kind.name] ?? 0) : 0);
  const rows = $derived(kind ? shape(items, { kind: kind.name, q, filters: active, sort }) : []);
  const narrowed = $derived(q.trim() !== '' || Object.values(active).some((v) => v !== ''));

  // The URL carries the choices (replace, not push: a filter is not a step).
  $effect(() => {
    if (phase !== 'ready' || !kind || !view) return;
    // a plain object on purpose: it is built and written to the address, never read by the page
    // eslint-disable-next-line svelte/prefer-svelte-reactivity
    const p = new URLSearchParams();
    p.set('kind', kind.name);
    if (view.id !== defaultView(kind).id) p.set('view', view.id);
    if (sortOver && sort?.column === sortOver.column) {
      p.set('sort', sortOver.column);
      p.set('dir', sortOver.dir);
    }
    if (q.trim()) p.set('q', q.trim());
    for (const c of filterCols) if (filters[c.name]) p.set(c.name, filters[c.name]!);
    history.replaceState(null, '', `${location.pathname}?${p.toString()}`);
  });

  function pickKind(name: string) {
    kindName = name;
    viewId = '';
    sortOver = null;
    filters = {};
    q = '';
  }

  function pickView(id: string) {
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

  // Table columns: a width in pixels per column; the title takes the rest.
  const WIDTH: Record<string, number> = { id: 96, title: 280, kind: 120, status: 120, tags: 200, updated: 112 };
  const widthOf = (name: string) => WIDTH[name] ?? 140;
  const template = $derived((view?.columns ?? []).map((c) => (c === 'title' ? `minmax(${widthOf(c)}px,1fr)` : `${widthOf(c)}px`)).join(' '));
  const minWidth = $derived((view?.columns ?? []).reduce((n, c) => n + widthOf(c) + 12, 24));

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

  const label = $derived(kind ? `${kind.label}, ${view?.label.toLowerCase() ?? ''}` : 'Items');
</script>

<div class="page">
  <h1>Views</h1>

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
    <div class="controls">
      <label class="field">
        <span>Kind</span>
        <select value={kind.name} onchange={(e) => pickKind(e.currentTarget.value)}>
          {#each kindList as k (k.name)}
            <option value={k.name}>{k.label} ({counts[k.name] ?? 0})</option>
          {/each}
        </select>
      </label>

      {#if kind.views.length > 1}
        <div class="seg" role="group" aria-label="Layout">
          {#each kind.views as v (v.id)}
            <button class="btn seg-btn" type="button" aria-pressed={v.id === view.id} onclick={() => pickView(v.id)}>{v.label}</button>
          {/each}
        </div>
      {/if}

      <label class="field grow">
        <span>Search these</span>
        <input type="search" bind:value={q} placeholder="Words in the id, title, status or tags" autocomplete="off" />
      </label>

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

      {#if sortCols.length > 0}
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

    {#if total === 0}
      <Empty
        title={`No ${kind.label.toLowerCase()} here`}
        why={localIndex.state === 'ok'
          ? `The copy on this device holds no ${kind.label.toLowerCase()}.`
          : 'The copy on this device holds none yet. It fills from the server when you are online.'}
      />
    {:else if rows.length === 0}
      <Empty title="Nothing matches" why="No item of this kind fits the words and filters above." />
      {#if narrowed}<div><button class="btn" type="button" onclick={clear}>Clear the filters</button></div>{/if}
    {:else}
      <div class="box">
        {#if view.layout === 'table'}
          <VirtualRows layout="table" items={rows} {resetKey} rowHeight={48} {label} itemKey={(i) => i.id} columns={template} {minWidth} header={tableHead} row={tableRow} />
        {:else}
          <VirtualRows layout="list" items={rows} {resetKey} rowHeight={64} {label} itemKey={(i) => i.id} row={listRow} />
        {/if}
      </div>
    {/if}
    <p class="note" role="status" data-views-footer>
      {rows.length} of {total} {kind.label.toLowerCase()}. {synced}.
    </p>
  {/if}
</div>

{#snippet tableHead()}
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
