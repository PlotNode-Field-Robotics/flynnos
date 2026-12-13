<script lang="ts">
  // GEM: the manual pages, read only (FT-706). On a wide window the list is on
  // the left, the page in the middle and "On this page" on the right; on a
  // phone it is the list, then the page, then Back. The list folds by section
  // (lib/gemList.svelte.ts). A page is drawn by the same safe Markdown reader
  // as everything else: no HTML is built from the text. The page is in the
  // address (?p=kind/name), so back, reload and a shared link work; the name
  // of a part opens its bigger page at that part.
  import { onMount, tick } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import Markdown from '../lib/Markdown.svelte';
  import { ApiFailure } from '../lib/api';
  import { navigateHref } from '../lib/router.svelte';
  import { fetchGemList, fetchGemPage, MAX_FIND, parsePageParam, searchGem, type GemHit, type GemList, type GemPage, type GemRow } from '../lib/gem';
  import { blockWith, findRows, groupOf, headings, hintOf, loadOpen, pieces, readable, saveOpen, sectionLabel, sectionOf, sections, titleOf, type Heading } from '../lib/gemList.svelte';
  import { splitWide } from '../lib/ticketSplit.svelte';

  const ANCHOR = 'gem-h';
  const MIN = 280;
  const USUAL = 340;
  const READ_MIN = 420;
  const WIDTH_KEY = 'flynnos-gem-list-width';
  const SIDE_KEY = 'flynnos-gem-side';

  /** What this device keeps under a key, or null (private mode has no storage). */
  function kept(key: string): string | null {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  }
  function keep(key: string, v: string | null) {
    try {
      if (v === null) localStorage.removeItem(key);
      else localStorage.setItem(key, v);
    } catch {
      // it lasts for this page only
    }
  }

  let list = $state<GemList | null>(null);
  let listFailed = $state(false);
  let text = $state('');
  let open = $state(parsePageParam(location.search));
  let page = $state<GemPage | null>(null);
  let pageState = $state<'idle' | 'loading' | 'missing' | 'failed'>('idle');

  const split = $derived(splitWide.current);
  const filtering = $derived(text.trim() !== '');
  /** The server's answer to the words in the box; `pages` is null when it gave none. */
  let hits = $state<{ text: string; pages: GemHit[] | null } | null>(null);
  const asked = $derived(hits?.text === text.trim() ? hits : null);
  const found = $derived(list && filtering ? findRows(list.pages, text, asked?.pages ?? null) : null);
  const lines = $derived(new Map(found?.map((f) => [f.row, f.line])));
  const tree = $derived(list ? sections(list.pages, found) : []);
  const shown = $derived(tree.reduce((n, s) => n + s.count, 0));
  const whole = $derived(list ? sections(list.pages).reduce((n, s) => n + s.count, 0) : 0);

  // ---- looking inside the pages ----

  const waiting = $derived(filtering && text.trim().length > 1 && !asked);

  $effect(() => {
    const want = text.trim();
    if (want.length < 2 || hits?.text === want) return;
    const mine = new AbortController();
    const t = setTimeout(() => {
      searchGem(want, mine.signal).then(
        (pages) => (hits = { text: want, pages }),
        () => {
          if (!mine.signal.aborted) hits = { text: want, pages: null };
        },
      );
    }, 180);
    return () => {
      clearTimeout(t);
      mine.abort();
    };
  });

  /** The address of a row; with the line that matched, the page opens there. */
  function hrefOf(r: GemRow): string {
    const line = lines.get(r);
    return `/help?p=${r.kind}/${r.slug}${line ? `&at=${encodeURIComponent(line)}` : ''}`;
  }

  // ---- which sections are open ----

  let unfolded = $state(loadOpen());
  /** Closed by hand while filtering: the filter opens everything it finds. */
  let shut = $state<string[]>([]);

  const isOpen = (key: string) => (filtering ? !shut.includes(key) : unfolded.includes(key));

  function toggle(key: string) {
    if (filtering) {
      shut = shut.includes(key) ? shut.filter((k) => k !== key) : [...shut, key];
      return;
    }
    unfolded = unfolded.includes(key) ? unfolded.filter((k) => k !== key) : [...unfolded, key];
    saveOpen(unfolded);
  }

  /** The section and group of the open page. */
  const here = $derived.by(() => {
    if (!page) return [];
    const s = sectionOf(page);
    return [s, `${s}/${groupOf(page)}`];
  });

  function collapseAll() {
    unfolded = unfolded.filter((k) => here.includes(k));
    saveOpen(unfolded);
  }

  // ---- the page ----

  let readEl = $state<HTMLElement | null>(null);
  let readWidth = $state(0);
  let side = $state(kept(SIDE_KEY) !== 'off');
  const body = $derived(page ? readable(page.body) : '');
  const toc = $derived(page ? headings(body, ANCHOR, page.sections) : []);
  const room = $derived(split && readWidth >= 900);
  const sideOpen = $derived(room && side && toc.length > 1);

  async function loadList() {
    listFailed = false;
    try {
      list = await fetchGemList();
    } catch {
      listFailed = true;
      return;
    }
    await tick();
    showRow();
  }

  /** Brings the open page's row into view; the list and the page may come in either order. */
  function showRow() {
    document.querySelector('[data-gem-list] [aria-current="page"]')?.scrollIntoView({ block: 'nearest' });
  }

  let lit: HTMLElement | undefined;
  /** Goes to the text that was searched for, and marks it. */
  function showText(line: string): boolean {
    const el = readEl ? blockWith(readEl.querySelector('.md') ?? readEl, line) : undefined;
    if (!el) return false;
    el.scrollIntoView({ block: 'center' });
    el.classList.add('found');
    lit = el;
    return true;
  }

  let ac: AbortController | undefined;
  async function loadPage(want: { kind: string; slug: string } | null) {
    ac?.abort();
    lit?.classList.remove('found');
    const line = new URLSearchParams(location.search).get('at');
    if (!want) {
      page = null;
      pageState = 'idle';
      return;
    }
    pageState = 'loading';
    const mine = new AbortController();
    ac = mine;
    try {
      let got = await fetchGemPage(want.kind, want.slug, mine.signal);
      let part: string | null = null;
      const host = got.part_of ? parsePageParam(`?p=${got.part_of}`) : null;
      if (host) {
        part = `${got.kind}/${got.slug}`;
        got = await fetchGemPage(host.kind, host.slug, mine.signal);
      }
      if (mine.signal.aborted) return;
      page = got;
      pageState = 'idle';
      const fresh = here.filter((k) => !unfolded.includes(k));
      if (fresh.length > 0) {
        unfolded = [...unfolded, ...fresh];
        saveOpen(unfolded);
      }
      await tick();
      if (mine.signal.aborted) return;
      const at = part ? toc.find((h) => h.page === part) : undefined;
      if (at) goTo(at, false);
      else if (line && showText(line)) {
        // it is in view
      } else if (split) readEl?.scrollTo(0, 0);
      else scrollTo(0, 0);
      showRow();
    } catch (e) {
      if (mine.signal.aborted) return;
      page = null;
      pageState = e instanceof ApiFailure && e.status === 404 ? 'missing' : 'failed';
    }
  }

  function sync() {
    open = parsePageParam(location.search);
    void loadPage(open);
  }

  /** A plain click; anything else (a new tab, say) is the browser's. */
  const plain = (e: MouseEvent) => !(e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey);

  /** Links to GEM pages, in the list and in a text, open here. */
  function follow(e: MouseEvent) {
    const a = (e.target as Element).closest?.('a');
    const href = a?.getAttribute('href') ?? '';
    if (!plain(e) || !(href === '/help' || href.startsWith('/help?p='))) return;
    e.preventDefault();
    if (href !== location.pathname + location.search) navigateHref(href);
    sync();
  }

  function goTo(h: Heading, focus: boolean) {
    const el = document.getElementById(h.id);
    el?.scrollIntoView({ block: 'start' });
    if (focus && el) {
      el.tabIndex = -1;
      el.focus({ preventScroll: true });
    }
  }

  function flipSide() {
    side = !side;
    keep(SIDE_KEY, side ? null : 'off');
  }

  // ---- the line between the list and the page ----

  let total = $state(0);
  let width = $state(Number(kept(WIDTH_KEY)) || USUAL);
  let drag = $state<{ x: number; w: number } | null>(null);
  const widest = $derived(total > 0 ? Math.max(MIN, total - READ_MIN - 1) : 2000);
  const hold = (w: number) => Math.round(Math.min(widest, Math.max(MIN, w)));
  const listW = $derived(hold(width));

  function setWidth(w: number) {
    width = hold(w);
    keep(WIDTH_KEY, width === USUAL ? null : String(width));
  }

  function dragStart(e: PointerEvent) {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    el.focus();
    drag = { x: e.clientX, w: listW };
  }

  function dragEnd() {
    if (!drag) return;
    drag = null;
    setWidth(width);
  }

  function lineKey(e: KeyboardEvent) {
    const step = e.shiftKey ? 64 : 16;
    const to = e.key === 'ArrowLeft' ? listW - step : e.key === 'ArrowRight' ? listW + step : e.key === 'Home' ? MIN : e.key === 'End' ? widest : null;
    if (to === null) return;
    e.preventDefault();
    setWidth(to);
  }

  onMount(() => {
    void loadList();
    void loadPage(open);
    addEventListener('popstate', sync);
    return () => {
      removeEventListener('popstate', sync);
      ac?.abort();
    };
  });
</script>

{#snippet tocLinks()}
  <ul class="toc">
    {#each toc as h (h.id)}
      <li>
        <button type="button" class:sub={h.level > 2} onclick={() => goTo(h, true)}>{h.text}</button>
      </li>
    {/each}
  </ul>
{/snippet}

<!-- the clicks are on links inside, which take the keyboard themselves -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="gem"
  class:split
  class:dragging={drag !== null}
  data-gem
  bind:clientWidth={total}
  style:--list-w={split ? `${listW}px` : undefined}
  onclick={follow}
>
  {#if split || !open}
    <div class="list" id="gem-list" data-gem-list>
      <div class="head">
        <h1 class="sr">GEM</h1>
        <div class="filter">
          <Icon name="search" />
          <input
            type="search"
            aria-label="Find a page"
            placeholder="Find a page"
            autocomplete="off"
            maxlength={MAX_FIND}
            value={text}
            oninput={(e) => {
              text = e.currentTarget.value;
              shut = [];
            }}
          />
        </div>
        <div class="count">
          <span role="status" data-testid="help-count">
            {#if list}{waiting ? 'Looking' : filtering ? `${shown} found` : `${whole} pages`}{/if}
          </span>
          <button type="button" class="quiet-btn" onclick={collapseAll} disabled={filtering || unfolded.length === 0}>Collapse all</button>
        </div>
      </div>

      <nav class="rows" aria-label="GEM pages">
        {#if list === null && !listFailed}
          <p class="quiet" role="status">Loading the pages</p>
        {:else if listFailed}
          <p class="quiet" role="status">The pages are not available right now.</p>
          <button type="button" class="again" onclick={() => void loadList()}>Try again</button>
        {:else}
          {#if filtering && asked?.pages === null}<p class="quiet">Only names were searched: the text is not available right now.</p>{/if}
          {#each tree as s (s.key)}
            <section class:apart={s.key === 'agents'} data-section={s.key}>
              <h2 class="fold" class:here={here.includes(s.key)}>
                <button type="button" aria-expanded={isOpen(s.key)} onclick={() => toggle(s.key)}>
                  <span class="arrow" class:down={isOpen(s.key)}><Icon name="chevron" /></span>
                  <span class="label">{s.label}</span>
                  <span class="n">{s.count}</span>
                </button>
              </h2>
              {#if isOpen(s.key)}
                {#each s.groups as g (g.key)}
                  {#if g.label}
                    <h3 class="fold small" class:here={here.includes(g.key)}>
                      <button type="button" aria-expanded={isOpen(g.key)} onclick={() => toggle(g.key)}>
                        <span class="arrow" class:down={isOpen(g.key)}><Icon name="chevron" /></span>
                        <span class="label">{g.label}</span>
                        <span class="n">{g.rows.length}</span>
                      </button>
                    </h3>
                  {/if}
                  {#if !g.label || isOpen(g.key)}
                    <ul>
                      {#each g.rows as r (`${r.kind}/${r.slug}`)}
                        {@const line = lines.get(r)}
                        {@const on = page !== null && page.kind === r.kind && page.slug === r.slug}
                        <li>
                          <a class="row" class:on aria-current={on ? 'page' : undefined} href={hrefOf(r)}>
                            <span class="name">{titleOf(r)}</span>
                            {#if r.stub}<span class="towrite">Not written yet</span>{/if}
                            {#if line}<span class="hint">{#each pieces(line, text) as p, i (i)}{#if p.on}<mark>{p.text}</mark>{:else}{p.text}{/if}{/each}</span>
                            {:else if !r.stub && hintOf(r)}<span class="hint">{hintOf(r)}</span>{/if}
                          </a>
                        </li>
                      {/each}
                    </ul>
                  {/if}
                {/each}
              {/if}
            </section>
          {:else}
            {#if !waiting}<p class="quiet">No page matches that.</p>{/if}
          {/each}
        {/if}
      </nav>
    </div>
  {/if}

  {#if split}
    <!-- a focusable separator is a widget in WAI-ARIA (the window splitter pattern), which the lint does not know -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class="line"
      role="separator"
      tabindex="0"
      aria-orientation="vertical"
      aria-label="Resize the page list"
      aria-controls="gem-list"
      aria-valuenow={listW}
      aria-valuemin={MIN}
      aria-valuemax={widest}
      title="Drag to resize, double-click to reset"
      onpointerdown={dragStart}
      onpointermove={(e) => {
        if (drag) width = hold(drag.w + e.clientX - drag.x);
      }}
      onpointerup={dragEnd}
      onpointercancel={dragEnd}
      onlostpointercapture={dragEnd}
      ondblclick={() => setWidth(USUAL)}
      onkeydown={lineKey}
    ></div>
  {/if}

  {#if split || open}
    <div class="read" class:withside={sideOpen} bind:clientWidth={readWidth}>
      <article class="doc" bind:this={readEl} aria-busy={pageState === 'loading'}>
        <div class="in">
          {#if !split}<p class="back"><a href="/help">All pages</a></p>{/if}
          {#if pageState === 'missing' && open}
            <h1>No such page</h1>
            <p class="quiet">There is no page called {open.kind}/{open.slug}.</p>
          {:else if pageState === 'failed'}
            <p class="quiet" role="status">The page is not available right now.</p>
            <button type="button" class="again" onclick={() => sync()}>Try again</button>
          {:else if page}
            <p class="kick">{sectionLabel(page)}</p>
            <div class="title">
              <h1>{titleOf(page)}</h1>
              {#if room && toc.length > 1}
                <button type="button" class="icon-btn" aria-pressed={side} aria-label="On this page" title="On this page" onclick={flipSide}><Icon name="panel" /></button>
              {/if}
            </div>
            {#if titleOf(page) !== page.id}<p class="exact">{page.id}</p>{/if}
            {#if page.stub}
              <p class="notyet">This page is not written yet.</p>
            {:else}
              {#if hintOf(page)}<p class="sum" data-testid="help-meta">{hintOf(page)}</p>{/if}
              {#if !room && toc.length > 1}
                <details class="fold-toc">
                  <summary>On this page</summary>
                  {@render tocLinks()}
                </details>
              {/if}
              <div data-testid="help-body"><Markdown source={body} anchor={ANCHOR} /></div>
            {/if}
            {#if page.truncated}<p class="quiet">This page was cut short.</p>{/if}
          {:else if pageState === 'loading'}
            <p class="quiet" role="status">Loading the page</p>
          {:else}
            <p class="empty">Pick a page from the list.</p>
          {/if}
        </div>
      </article>
      {#if sideOpen}
        <aside class="side" aria-label="On this page">
          <h2>On this page</h2>
          {@render tocLinks()}
        </aside>
      {/if}
    </div>
  {/if}
</div>

<style>
  .gem {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
  }

  .gem.split {
    grid-template-columns: var(--list-w, 340px) 1px minmax(0, 1fr);
    /* edge to edge under the top bar, like Tickets: the shell's padding is taken back */
    margin: calc(-1 * var(--sp-5)) calc(-1 * var(--sp-6)) calc(-1 * var(--sp-6));
    height: calc(100dvh - var(--safe-t) - var(--top-h));
    min-height: 480px;
    overflow: hidden;
  }

  .list {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }

  .split .list {
    background: var(--ink);
  }

  .head {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding-bottom: var(--sp-2);
  }

  .split .head {
    padding: var(--sp-3) var(--sp-3) var(--sp-1);
    border-bottom: 1px solid var(--line);
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .filter {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    padding: 0 var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    color: var(--text-dim);
  }

  .filter:focus-within {
    border-color: var(--live);
  }

  .filter input {
    flex: 1;
    min-width: 0;
    min-height: 42px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    outline: none;
  }

  .count {
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .quiet-btn {
    min-height: 44px;
    padding: 0 var(--sp-2);
    border: 0;
    background: none;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .quiet-btn:hover:not(:disabled) {
    color: var(--text);
  }

  .quiet-btn:disabled {
    visibility: hidden;
  }

  .split .rows {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 0 var(--sp-2) var(--sp-6);
  }

  .apart {
    margin-top: var(--sp-5);
    border-top: 1px solid var(--line);
  }

  /* a section's line stays at the top while its pages scroll under it */
  .fold {
    position: sticky;
    z-index: 2;
    top: calc(var(--safe-t) + var(--top-h));
    margin: 0;
    background: var(--ink);
    font-size: var(--fs-m);
    font-weight: 600;
  }

  .fold.small {
    z-index: 1;
    top: calc(var(--safe-t) + var(--top-h) + 44px);
    padding-left: var(--sp-3);
    font-size: var(--fs-s);
    font-weight: 500;
  }

  .split .fold {
    top: 0;
  }

  .split .fold.small {
    top: 44px;
  }

  .fold button {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    width: 100%;
    min-height: 44px;
    padding: 0 var(--sp-2) 0 var(--sp-1);
    border: 0;
    border-radius: var(--radius-s);
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
  }

  .fold.small button {
    color: var(--text-dim);
  }

  .fold button:hover {
    background: var(--ink-2);
  }

  .fold.here button {
    color: var(--live);
  }

  .label {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .n {
    color: var(--text-dim);
    font-size: var(--fs-s);
    font-weight: 400;
  }

  .arrow {
    display: inline-flex;
    transform: scale(0.75);
    color: var(--text-dim);
  }

  .arrow.down {
    transform: scale(0.75) rotate(90deg);
  }

  .rows ul,
  .toc {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    column-gap: var(--sp-2);
    min-height: 44px;
    /* clear of the section and group lines that stay at the top */
    scroll-margin: 96px 0 var(--sp-4);
    padding: 9px var(--sp-3) 9px var(--sp-6);
    border-radius: var(--radius-s);
    color: inherit;
    text-decoration: none;
  }

  .row:hover {
    background: var(--ink-2);
  }

  .row.on {
    background: var(--live-soft);
    box-shadow: inset 3px 0 0 var(--live);
  }

  .name {
    flex: 1;
    min-width: 0;
    font-weight: 600;
    overflow-wrap: anywhere;
  }

  .hint {
    flex-basis: 100%;
    color: var(--text-dim);
    font-size: var(--fs-s);
    line-height: 1.4;
  }

  .hint mark {
    background: none;
    color: var(--live);
    font-weight: 600;
  }

  /* the text a search opened the page at */
  .in :global(.md .found) {
    background: var(--live-soft);
    box-shadow: 0 0 0 4px var(--live-soft);
    border-radius: 2px;
  }

  .towrite {
    color: var(--needs);
    font-size: var(--fs-s);
  }

  .line {
    position: relative;
    z-index: 3;
    background: var(--line);
    cursor: col-resize;
    touch-action: none;
    outline: none;
  }

  .line::after {
    content: '';
    position: absolute;
    inset: 0 -5px;
  }

  .line:hover,
  .line:focus-visible,
  .dragging .line {
    background: var(--live);
    box-shadow: 0 0 0 1px var(--live);
  }

  .gem.dragging,
  .gem.dragging :global(*) {
    user-select: none;
    -webkit-user-select: none;
    cursor: col-resize;
  }

  .read {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
    min-height: 0;
  }

  .read.withside {
    grid-template-columns: minmax(0, 1fr) 260px;
  }

  .doc {
    min-width: 0;
  }

  .split .doc {
    overflow-y: auto;
    padding: 0 var(--sp-4);
  }

  /* the strip the text is read on: a little wider than the text, and it hides the grid */
  .in {
    --ink-2: var(--page-2);
    --ink-3: var(--page-2);
    max-width: calc(720px + 2 * var(--sp-6));
    min-height: 100%;
    margin: 0 auto;
    padding: var(--sp-5) var(--sp-6) var(--sp-6);
    border: solid var(--line);
    border-width: 0 1px;
    background: var(--page);
  }

  /* on a phone it goes from edge to edge */
  .gem:not(.split) .in {
    max-width: none;
    min-height: 70dvh;
    margin: calc(-1 * var(--sp-3)) calc(-1 * var(--sp-4)) 0;
    padding: var(--sp-2) var(--sp-4) var(--sp-5);
    border-width: 0;
  }

  .in :global(.md) {
    max-width: none;
    line-height: 1.7;
  }

  /* a heading that was jumped to stops under the phone's top bar */
  .in :global(.md :is(h2, h3, h4)) {
    scroll-margin-top: calc(var(--safe-t) + var(--top-h) + var(--sp-3));
    outline: none;
  }

  .split .in :global(.md :is(h2, h3, h4)) {
    scroll-margin-top: var(--sp-3);
  }

  .kick,
  .exact,
  .sum {
    margin: 0;
    color: var(--text-dim);
  }

  .kick {
    font-size: var(--fs-s);
  }

  .title {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-2);
  }

  .title h1 {
    flex: 1;
    min-width: 0;
    margin: 2px 0 0;
    overflow-wrap: anywhere;
  }

  .exact {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
  }

  .sum {
    margin: var(--sp-2) 0 var(--sp-4);
    font-size: var(--fs-l);
  }

  .notyet {
    margin-top: var(--sp-4);
    color: var(--needs);
  }

  .icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 44px;
    height: 44px;
    flex: none;
    border: 0;
    border-radius: var(--radius-s);
    background: none;
    color: var(--text-dim);
  }

  .icon-btn:hover {
    background: var(--ink-3);
    color: var(--text);
  }

  .side {
    overflow-y: auto;
    padding: var(--sp-5) var(--sp-3);
    border-left: 1px solid var(--line);
    background: var(--ink);
  }

  .side h2 {
    margin: 0 0 var(--sp-1) var(--sp-2);
    color: var(--text-dim);
    font-size: var(--fs-s);
    font-weight: 600;
  }

  .toc button {
    width: 100%;
    min-height: 36px;
    padding: var(--sp-1) var(--sp-2);
    border: 0;
    border-radius: var(--radius-s);
    background: none;
    color: var(--text);
    font-size: var(--fs-s);
    text-align: left;
    overflow-wrap: anywhere;
  }

  .toc button:hover {
    background: var(--ink-3);
  }

  .toc button.sub {
    padding-left: var(--sp-5);
    color: var(--text-dim);
  }

  .fold-toc {
    margin: 0 0 var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .fold-toc summary {
    min-height: 44px;
    padding: 11px var(--sp-3);
    cursor: pointer;
  }

  .fold-toc .toc {
    padding: 0 var(--sp-2) var(--sp-2);
  }

  .fold-toc .toc button {
    min-height: 44px;
  }

  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .rows .quiet {
    padding: var(--sp-3);
  }

  .empty {
    padding: 20vh 0;
    color: var(--text-dim);
    text-align: center;
  }

  .back {
    margin: 0;
  }

  .back a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }

  .again {
    min-height: 44px;
  }
</style>
