<script lang="ts">
  // GEM: the manual pages, read only (FT-706). On a wide window the list is on
  // the left, the page in the middle and "On this page" on the right; on a
  // phone it is the list, then the page, then Back. The list folds by section
  // (lib/gemList.svelte.ts). A page is drawn by the same safe Markdown reader
  // as everything else: no HTML is built from the text. The page is in the
  // address (?p=kind/name), so back, reload and a shared link work; the name
  // of a part opens its bigger page at that part.
  import { onMount, tick, untrack } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import Markdown from '../lib/Markdown.svelte';
  import MarkLayer from '../lib/MarkLayer.svelte';
  import MarkNotes from '../lib/MarkNotes.svelte';
  import Sheet from '../lib/Sheet.svelte';
  import { ApiFailure } from '../lib/api';
  import { MENU } from '../lib/menu';
  import { SCREENS, navigateHref, route } from '../lib/router.svelte';
  import { fetchGemList, fetchGemPage, MAX_FIND, parsePageParam, searchGem, type GemHit, type GemList, type GemPage, type GemRow } from '../lib/gem';
  import { addRecent, blockWith, findRows, groupOf, headings, hintOf, loadOpen, loadRecent, pieces, readable, saveOpen, sectionLabel, sectionOf, sections, statusDots, titleOf, type Heading } from '../lib/gemList.svelte';
  import { splitWide } from '../lib/ticketSplit.svelte';
  import { blocks } from '../lib/markdown';
  import { flash } from '../lib/markDom';
  import { drawPlan, layoutOf, place, type Drawn, type Style } from '../lib/markPlace';
  import { all as allMarks, favourites, leaveMarks, marks, onTarget, refOf, refresh as readMarks, setStar, startMarks, starsOf, type Card, type Lost } from '../lib/marks.svelte';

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

  // ---- the front page (FT-713) ----

  const WHAT: Record<string, string> = {
    screens: 'What each screen does and how to use it',
    records: 'Tickets, decisions and everything else FlynnOS keeps',
    terminal: 'Commands and settings for ARCADE',
    agents: 'What the AIs use. Search finds these too',
  };
  let recent = $state(loadRecent());
  /** The pages opened last; one that is gone from the server is left out. */
  const lately = $derived(recent.flatMap((k) => list?.pages.filter((r) => `${r.kind}/${r.slug}` === k) ?? []));
  const best = $derived(
    (found ?? [])
      .slice()
      .sort((a, b) => a.rank - b.rank || titleOf(a.row).localeCompare(titleOf(b.row)))
      .slice(0, 12)
      .map((f) => f.row),
  );
  /** The words were typed in the big box, so the answers show under it. */
  let big = $state(false);

  function find(words: string, inBig: boolean) {
    text = words;
    big = inBig;
    shut = [];
  }

  /** Enter in either find box opens the best answer (the first under "Found"). */
  function enter(e: KeyboardEvent) {
    const first = best[0];
    if (e.key !== 'Enter' || e.isComposing || !filtering || !first) return;
    e.preventDefault();
    navigateHref(hrefOf(first));
  }

  /** A section's card: opens it in the list and brings it into view. */
  async function openSection(key: string) {
    if (!unfolded.includes(key)) {
      unfolded = [...unfolded, key];
      saveOpen(unfolded);
    }
    await tick();
    const el = document.querySelector<HTMLElement>(`[data-gem-list] [data-section="${key}"]`);
    el?.scrollIntoView({ block: 'start' });
    el?.querySelector('button')?.focus({ preventScroll: true });
  }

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
  const dots = $derived(statusDots(toc));
  const room = $derived(split && readWidth >= 900);

  // ---- marks: highlights, notes and stars (FT-716) ----
  // Drawn by the Markdown component from the page's plain text, so they never
  // change the page, its links or its code. With no marks route on the server
  // nothing here shows and the page is as it always was.

  const marksOn = $derived(marks.state === 'ready');
  const target = $derived(page ? `gem:${page.kind}/${page.slug}` : null);
  const everything = $derived(marksOn ? allMarks() : []);
  const mine = $derived(target ? onTarget(everything, target) : []);
  /** The words of the page can be marked. */
  const layout = $derived(marksOn && page && !page.stub ? layoutOf(blocks(body)) : null);
  const seen = $derived.by(() => {
    const cards: Card[] = [];
    const lost: Lost[] = [];
    const drawn: Drawn[] = [];
    // a plain Map on purpose: it is built fresh each time and nothing watches it
    // eslint-disable-next-line svelte/prefer-svelte-reactivity
    const where = new Map<string, { start: number; end: number; style: Style; t: number }>();
    if (!layout) return { cards, lost, drawn, where };
    const found = [];
    for (const m of mine) {
      if (m.style === 'page_note' || m.style === 'star') continue;
      const p = place(layout, m);
      if (p.ok) found.push({ m, start: p.start, end: p.end });
      else lost.push({ m, why: p.why });
    }
    found.sort((a, b) => a.start - b.start || a.end - b.end);
    let n = 0;
    for (const f of found) {
      const num = f.m.note ? ++n : null;
      cards.push({ m: f.m, n: num });
      drawn.push({ id: refOf(f.m), style: f.m.style, start: f.start, end: f.end, n: num, t: f.m.created_ms });
      where.set(refOf(f.m), { start: f.start, end: f.end, style: f.m.style, t: f.m.created_ms });
    }
    return { cards, lost, drawn, where };
  });
  const marking = $derived(layout ? { layout, plan: drawPlan(layout, seen.drawn) } : undefined);
  const starred = $derived(target !== null && starsOf(mine, target).length > 0);
  const favs = $derived(
    favourites(everything).flatMap((t) => list?.pages.find((r) => `gem:${r.kind}/${r.slug}` === t) ?? []),
  );
  let bodyEl = $state<HTMLElement | null>(null);
  /** The mark whose note is being written, and the one whose words are being picked again. */
  let editing = $state<string | null>(null);
  let replacing = $state<string | null>(null);
  let notesSheet = $state(false);

  const sideOpen = $derived(room && side && (toc.length > 1 || layout !== null));
  const notesInline = $derived(sideOpen && layout !== null);

  function openNotes() {
    if (notesInline) {
      const box = document.querySelector<HTMLElement>('[data-testid="mark-notes"] textarea');
      box?.scrollIntoView({ block: 'nearest' });
      box?.focus();
    } else notesSheet = true;
  }

  function writeNote(id: string) {
    editing = id;
    if (!notesInline) notesSheet = true;
  }

  async function showMark(id: string) {
    notesSheet = false;
    await tick();
    if (bodyEl) flash(bodyEl, id, matchMedia('(prefers-reduced-motion: reduce)').matches);
  }

  function pickAgain(id: string) {
    notesSheet = false;
    replacing = id;
  }

  // the page, or the front page, is read for marks when it opens
  $effect(() => {
    const t = target ?? undefined;
    untrack(() => void readMarks(t));
  });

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

  /** The part being read, for "On this page": the last heading above the top third. */
  let current = $state('');
  let held = 0;
  function follows() {
    if (!readEl || toc.length === 0 || Date.now() < held) return;
    const line = readEl.getBoundingClientRect().top + readEl.clientHeight / 3;
    const end = readEl.scrollTop > 0 && readEl.scrollTop + readEl.clientHeight >= readEl.scrollHeight - 2;
    const above = toc.filter((h) => (document.getElementById(h.id)?.getBoundingClientRect().top ?? Infinity) < (end ? Infinity : line));
    current = above.at(-1)?.id ?? '';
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
      current = '';
      recent = addRecent(recent, `${got.kind}/${got.slug}`);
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
      follows();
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

  /** The screen a page is about, when it has an address of its own to open (FT-1677). */
  const about = $derived.by(() => {
    if (page?.kind !== 'web-screen') return null;
    const s = SCREENS.find((x) => x.id === page!.slug);
    if (!s) return null;
    // Tickets and Codex open through their menu entry, which carries the query
    const entry = MENU.find((m) => m.screen === s.id && !m.help);
    return { href: entry?.href ?? s.href, key: entry?.key, label: entry?.label ?? s.label };
  });

  function openScreen(e: MouseEvent) {
    if (!about || !plain(e)) return;
    e.preventDefault();
    navigateHref(about.href, about.key);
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
    else sync();
  }

  function goTo(h: Heading, focus: boolean) {
    const el = document.getElementById(h.id);
    el?.scrollIntoView({ block: 'start' });
    // the scroll this starts must not light the part above a short one
    current = h.id;
    held = Date.now() + 200;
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

  // every step that lands here opens its page: a link, the ? or GEM in the menu, Back
  $effect(() => {
    void route.search;
    void route.n;
    if (route.view === 'help') untrack(sync);
  });

  onMount(() => {
    void loadList();
    startMarks();
    return () => {
      ac?.abort();
      leaveMarks();
    };
  });
</script>

{#snippet tocLinks()}
  <ul class="toc">
    {#each toc as h (h.id)}
      <li>
        <button type="button" class:sub={h.level > 2} class:cur={h.id === current} aria-current={h.id === current ? 'true' : undefined} onclick={() => goTo(h, true)}>{h.text}</button>
      </li>
    {/each}
  </ul>
{/snippet}

{#snippet notes(t: string, sheet = false)}
  <MarkNotes {sheet} target={t} all={mine} cards={seen.cards} lost={seen.lost} {editing} onedit={(id) => (editing = id)} onshow={(id) => void showMark(id)} onplace={pickAgain} />
{/snippet}

{#snippet starred_pages()}
  {#if favs.length > 0}
    <section class="favs" aria-labelledby="gem-favs" data-testid="gem-favs">
      <h2 id="gem-favs">Favourites</h2>
      <ul>
        {#each favs as r (`${r.kind}/${r.slug}`)}
          <li><a href={`/help?p=${r.kind}/${r.slug}`}><Icon name="star" />{titleOf(r)}</a></li>
        {/each}
      </ul>
    </section>
  {/if}
{/snippet}

{#snippet recents()}
  {#if lately.length > 0}
    <section class="lately" aria-labelledby="gem-lately">
      <h2 id="gem-lately">Recently opened</h2>
      <ul>
        {#each lately.slice(0, split ? 6 : 3) as r (`${r.kind}/${r.slug}`)}
          <li><a href={`/help?p=${r.kind}/${r.slug}`}><b>{titleOf(r)}</b><span>{sectionLabel(r)}</span></a></li>
        {/each}
      </ul>
    </section>
  {/if}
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
        {#if !split || open}<h1 class="sr">GEM</h1>{/if}
        <div class="filter">
          <Icon name="search" />
          <input
            type="search"
            aria-label="Find a page"
            placeholder="Find a page"
            autocomplete="off"
            maxlength={MAX_FIND}
            value={text}
            oninput={(e) => find(e.currentTarget.value, false)}
            onkeydown={enter}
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
          {#if !split && !filtering}{@render starred_pages()}{@render recents()}{/if}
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
      <article class="doc" bind:this={readEl} aria-busy={pageState === 'loading'} onscroll={follows}>
        <div class="in">
          {#if !split}<p class="back"><a href="/help">All pages</a></p>{/if}
          {#if pageState === 'missing' && open}
            <h1>No such page</h1>
            <p class="quiet">There is no page called {open.kind}/{open.slug}.</p>
          {:else if pageState === 'failed'}
            <p class="quiet" role="status">The page is not available right now.</p>
            <button type="button" class="again" onclick={() => sync()}>Try again</button>
          {:else if page}
            <p class="kick">{#if split}<a href="/help">GEM</a> / {/if}{sectionLabel(page)}</p>
            <div class="title">
              <h1>{titleOf(page)}</h1>
              {#if marksOn && target}
                <button
                  type="button"
                  class="icon-btn star"
                  class:on={starred}
                  aria-pressed={starred}
                  aria-label="Favourite"
                  title={starred ? 'Take away from favourites' : 'Add to favourites'}
                  data-testid="mark-star"
                  onclick={() => setStar(target, !starred)}><Icon name="star" /></button>
                {#if layout}
                  <button type="button" class="icon-btn" aria-label="Your notes" title="Your notes" data-testid="mark-notes-button" onclick={openNotes}><Icon name="note" /></button>
                {/if}
              {/if}
              {#if room && (toc.length > 1 || layout)}
                <button type="button" class="icon-btn" aria-pressed={side} aria-label="On this page" title="On this page" onclick={flipSide}><Icon name="panel" /></button>
              {/if}
            </div>
            {#if titleOf(page) !== page.id}<p class="exact">{page.id}</p>{/if}
            {#if page.stub}
              <p class="notyet">This page is not written yet.</p>
            {:else}
              {#if hintOf(page)}<p class="sum" data-testid="help-meta">{hintOf(page)}</p>{/if}
              {#if about}<p class="openit"><a href={about.href} onclick={openScreen}>Open {about.label}</a></p>{/if}
              {#if !room && toc.length > 1}
                <details class="fold-toc">
                  <summary>On this page</summary>
                  {@render tocLinks()}
                </details>
              {/if}
              <div data-testid="help-body" class="helpbody" tabindex="-1" bind:this={bodyEl}><Markdown source={body} anchor={ANCHOR} boxed {dots} {marking} /></div>
            {/if}
            {#if page.truncated}<p class="quiet">This page was cut short.</p>{/if}
          {:else if pageState === 'loading'}
            <p class="quiet" role="status">Loading the page</p>
          {:else}
            <div class="front" data-testid="gem-front">
              <h1>GEM</h1>
              <p class="kick">The FlynnOS manual</p>
              <div class="filter bigbox">
                <Icon name="search" />
                <input
                  type="search"
                  aria-label="Search every page"
                  placeholder="What do you want to know?"
                  autocomplete="off"
                  maxlength={MAX_FIND}
                  value={text}
                  oninput={(e) => find(e.currentTarget.value, true)}
                  onkeydown={enter}
                />
              </div>
              {#if filtering && big}
                <section class="lately" aria-labelledby="gem-answers">
                  <h2 id="gem-answers">Found</h2>
                  {#if best.length > 0}
                    <ul>
                      {#each best as r (`${r.kind}/${r.slug}`)}
                        {@const line = lines.get(r)}
                        <li>
                          <a href={hrefOf(r)}>
                            <b>{titleOf(r)}</b><span>{sectionLabel(r)}</span>
                            <span class="hint">{#if line}{#each pieces(line, text) as p, i (i)}{#if p.on}<mark>{p.text}</mark>{:else}{p.text}{/if}{/each}{:else}{hintOf(r)}{/if}</span>
                          </a>
                        </li>
                      {/each}
                    </ul>
                    {#if shown > best.length}<p class="quiet">The list on the left shows all {shown}.</p>{/if}
                  {:else}
                    <p class="quiet">{waiting ? 'Looking' : 'No page matches that.'}</p>
                  {/if}
                </section>
              {:else}
                {@render starred_pages()}
                {#if tree.length > 0}
                  <h2>Sections</h2>
                  <div class="cards">
                    {#each tree as s (s.key)}
                      <button type="button" class="card" onclick={() => void openSection(s.key)}>
                        <b>{s.label}</b><span class="n">{s.count}</span>
                        <span class="what">{WHAT[s.key]}</span>
                      </button>
                    {/each}
                  </div>
                {/if}
                {@render recents()}
              {/if}
            </div>
          {/if}
        </div>
      </article>
      {#if sideOpen}
        <aside class="side" class:withnotes={notesInline} aria-label="On this page">
          {#if toc.length > 1}
            <div class="tocbox">
              <h2>On this page</h2>
              {@render tocLinks()}
            </div>
          {/if}
          {#if notesInline && target}
            <div class="yn">{@render notes(target)}</div>
          {/if}
        </aside>
      {/if}
    </div>
  {/if}

  {#if layout && target}
    <MarkLayer root={bodyEl} {layout} {target} placed={seen.where} {replacing} onnote={writeNote} onreplaced={() => (replacing = null)} />
    <Sheet open={notesSheet && !notesInline} title="Your notes" onclose={() => (notesSheet = false)}>
      {#if notesSheet && !notesInline}<div class="sheetnotes">{@render notes(target, true)}</div>{/if}
    </Sheet>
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
    font-size: 2.1rem;
    line-height: 1.2;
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

  /* with notes under it, the part list and the notes each scroll on their own */
  .side.withnotes {
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .tocbox {
    flex: 0 1 auto;
    max-height: 50%;
    min-height: 120px;
    overflow-y: auto;
  }

  .yn {
    flex: 1 1 auto;
    min-height: 0;
    margin-top: var(--sp-3);
    padding: var(--sp-4) var(--sp-1) var(--sp-3);
    border-top: 1px solid var(--line);
    overflow-y: auto;
  }

  .sheetnotes {
    padding: 0 var(--sp-4) var(--sp-4);
  }

  .icon-btn.on {
    color: #ffd646;
  }

  .icon-btn.on :global(path) {
    fill: currentColor;
  }

  .helpbody:focus {
    outline: none;
  }

  .favs ul {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
    margin: 0 0 var(--sp-5);
    padding: 0;
    list-style: none;
  }

  .favs a {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    padding: 0 var(--sp-4) 0 var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: 22px;
    background: color-mix(in srgb, var(--ink-3) 45%, transparent);
    color: var(--text);
    text-decoration: none;
  }

  .favs a :global(svg) {
    width: 16px;
    height: 16px;
    color: #ffd646;
  }

  .favs a :global(path) {
    fill: currentColor;
  }

  .favs a:hover {
    background: var(--live-soft);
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

  .toc button.cur {
    background: var(--live-soft);
    box-shadow: inset 3px 0 0 var(--live);
    color: var(--live);
    font-weight: 600;
  }

  .toc button.sub {
    padding-left: var(--sp-5);
  }

  .toc button.sub:not(.cur) {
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

  .kick a {
    color: inherit;
  }

  .front {
    padding-top: var(--sp-5);
  }

  .front h1 {
    margin: 0;
    font-size: 2.1rem;
  }

  .front h2,
  .favs h2,
  .lately h2 {
    margin: var(--sp-6) 0 var(--sp-3);
    color: var(--live);
    font-size: 1.35rem;
  }

  .rows .lately {
    margin-bottom: var(--sp-4);
  }

  .rows .lately h2 {
    margin: var(--sp-2) 0;
    font-size: var(--fs-m);
  }

  .bigbox {
    min-height: 60px;
    margin-top: var(--sp-5);
    padding: 0 var(--sp-4);
    border-color: var(--live);
    box-shadow: 0 0 0 4px var(--live-soft);
    font-size: var(--fs-l);
  }

  .bigbox input {
    min-height: 58px;
    font-size: inherit;
  }

  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: var(--sp-3);
  }

  .card,
  .lately ul {
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: color-mix(in srgb, var(--ink-3) 45%, transparent);
  }

  .card {
    display: flex;
    flex-wrap: wrap;
    align-content: start;
    align-items: baseline;
    gap: var(--sp-1) var(--sp-2);
    padding: var(--sp-3) var(--sp-4);
    box-shadow: inset 4px 0 0 var(--live);
    color: var(--text);
    text-align: left;
  }

  .card b {
    flex: 1;
    font-size: var(--fs-l);
  }

  .what {
    flex-basis: 100%;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .lately ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .lately li + li {
    border-top: 1px solid var(--line);
  }

  .lately a {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 var(--sp-3);
    min-height: 48px;
    padding: var(--sp-2) var(--sp-4);
    color: var(--text);
    text-decoration: none;
  }

  .lately a b {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .lately a span {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .card:hover,
  .lately a:hover {
    background: var(--live-soft);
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
