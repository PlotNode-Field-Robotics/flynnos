<script module lang="ts">
  // What the person picked stays while they read an article and come back.
  const keep = $state({ q: '', area: '', type: '', tag: '', has: [] as string[] });
</script>

<script lang="ts">
  // The Codex landing (Codex C3, FT-1030; build brief FT-1027): a big search,
  // the area tree with counts, facets (type, tags, has photos, PDF, claims,
  // sources differ, not checked by you), a "needs a look" strip, and every
  // page as a picture card, newest change first. A page with no picture shows
  // a plain tile that says what it is, never a stand-in picture (RL-16).
  //
  // On a phone the tree turns into a row of area chips, the facets fold away
  // under Filters, and the cards sit two to a row.
  //
  // Read only: a card opens the article (/i/CDX-n). The words go to the
  // server's Codex search; everything else narrows the cards here.
  import { onMount } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import LooseFiles from '../lib/LooseFiles.svelte';
  import Picture from '../lib/Picture.svelte';
  import { plainPreview } from '../lib/plain';
  import { MARK } from '../lib/item';
  import { itemHref, openItem } from '../lib/router.svelte';
  import {
    HAS,
    areaTree,
    areaWords,
    counts,
    differs,
    getLanding,
    hasIt,
    inArea,
    isUnchecked,
    markCounts,
    splitQuery,
    type AreaNode,
    type Card,
    type Has,
    type Landing,
  } from '../lib/codexLanding';

  // and it stays over a reload (FT-2010): the history entry holds a copy
  const kept = (history.state as { codex?: typeof keep } | null)?.codex;
  if (kept) Object.assign(keep, kept);
  $effect(() => {
    history.replaceState({ ...(history.state as object | null), codex: $state.snapshot(keep) }, '');
  });

  let data = $state<Landing | null>(null);
  let failed = $state(false);
  let loading = $state(true);
  /** The list of files on no page is open. */
  let loose = $state(false);
  /** Counted up to read the landing again. */
  let again = $state(0);

  const split = $derived(splitQuery(keep.q));

  // the server is asked again a moment after the last keystroke
  $effect(() => {
    const words = split.words;
    void again;
    const ctl = new AbortController();
    loading = true;
    const t = setTimeout(
      async () => {
        try {
          data = await getLanding(words, ctl.signal);
          failed = false;
        } catch {
          // a 401 already sent the person to sign-in (api.ts); a cancel is not a failure
          if (!ctl.signal.aborted) failed = true;
        } finally {
          if (!ctl.signal.aborted) loading = false;
        }
      },
      words ? 250 : 0,
    );
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  });

  let heading: HTMLHeadingElement | undefined = $state();
  onMount(() => heading?.focus());

  const all = $derived(data?.cards ?? []);
  /** Sources differ is worked out once per card. */
  const differSet = $derived(new Set(all.filter(differs).map((c) => c.id)));
  const differ = (c: Card) => differSet.has(c.id);

  /** The cards the search words leave, in the search's rank order. */
  const searched = $derived.by(() => {
    const s = data?.search;
    if (!split.words || !s) return all;
    const byId = new Map(all.map((c) => [c.id, c]));
    return s.hits.flatMap((h) => byId.get(h.id) ?? []);
  });
  const snippets = $derived(new Map((data?.search?.hits ?? []).map((h) => [h.id, h.snippet])));

  const facetHas = $derived([...new Set([...(keep.has as Has[]), ...split.has])]);

  function pass(c: Card, skip: 'area' | 'type' | 'tag' | 'has' | null = null): boolean {
    if (skip !== 'area' && keep.area && !inArea(c, keep.area)) return false;
    if (skip !== 'type' && keep.type && c.type !== keep.type) return false;
    if (skip !== 'tag' && keep.tag && !c.tags.includes(keep.tag)) return false;
    if (skip !== 'has' && !facetHas.every((h) => hasIt(c, h, differ))) return false;
    return true;
  }

  const shown = $derived(searched.filter((c) => pass(c)));
  // each facet counts what the other picks leave
  const tree = $derived(areaTree(searched.filter((c) => pass(c, 'area'))));
  const types = $derived(counts(searched.filter((c) => pass(c, 'type')).map((c) => c.type)));
  const tags = $derived(counts(searched.filter((c) => pass(c, 'tag')).flatMap((c) => c.tags)).slice(0, 24));
  const hasCounts = $derived(
    Object.fromEntries(HAS.map((h) => [h.value, searched.filter((c) => pass(c, 'has') && hasIt(c, h.value, differ)).length])) as Record<Has, number>,
  );

  // needs a look: over every page, whatever is picked
  const unchecked = $derived(all.filter((c) => isUnchecked(c)).length);
  const differN = $derived(differSet.size);
  const disputed = $derived(all.filter((c) => c.claims.some((x) => x.mark === 'disputed')).length);

  const narrowed = $derived(!!(split.words || keep.area || keep.type || keep.tag || facetHas.length));

  function toggleHas(h: Has) {
    keep.has = keep.has.includes(h) ? keep.has.filter((x) => x !== h) : [...keep.has, h];
  }
  function onlyHas(h: Has) {
    keep.has = [h];
    keep.area = '';
    keep.type = '';
    keep.tag = '';
  }
  function clearAll() {
    keep.q = '';
    keep.area = '';
    keep.type = '';
    keep.tag = '';
    keep.has = [];
  }

  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });
  const TYPE_WORD: Record<string, string> = {
    manual: 'Manual',
    job: 'Job',
    'how-to': 'How-to',
    reference: 'Reference',
    note: 'Note',
    file: 'File',
    words: 'Your words',
  };
  const typeWord = (t: string) => TYPE_WORD[t] ?? t;
</script>

{#snippet node(n: AreaNode, depth: number)}
  <li>
    <button type="button" class="area" style:padding-inline-start={`calc(var(--sp-2) + ${depth} * 0.9rem)`} aria-pressed={keep.area === n.path} onclick={() => (keep.area = keep.area === n.path ? '' : n.path)}>
      <span class="aname">{n.name}</span><span class="n">{n.n}</span>
    </button>
    {#if n.kids.length > 0}
      <ul>
        {#each n.kids as k (k.path)}{@render node(k, depth + 1)}{/each}
      </ul>
    {/if}
  </li>
{/snippet}

{#snippet facets()}
  <div class="fgroup" role="group" aria-label="Has">
    {#each HAS as h (h.value)}
      <button type="button" class="chip" aria-pressed={facetHas.includes(h.value)} disabled={split.has.includes(h.value)} onclick={() => toggleHas(h.value)}>
        {h.label} <span class="n">{hasCounts[h.value]}</span>
      </button>
    {/each}
  </div>
  {#if types.length > 0}
    <h3 class="fh">Type</h3>
    <div class="fgroup" role="group" aria-label="Type">
      {#each types as [t, n] (t)}
        <button type="button" class="chip" aria-pressed={keep.type === t} onclick={() => (keep.type = keep.type === t ? '' : t)}>{typeWord(t)} <span class="n">{n}</span></button>
      {/each}
    </div>
  {/if}
  {#if tags.length > 0}
    <h3 class="fh">Tags</h3>
    <div class="fgroup" role="group" aria-label="Tags">
      {#each tags as [t, n] (t)}
        <button type="button" class="chip" aria-pressed={keep.tag === t} onclick={() => (keep.tag = keep.tag === t ? '' : t)}>#{t} <span class="n">{n}</span></button>
      {/each}
    </div>
  {/if}
{/snippet}

{#snippet card(c: Card)}
  {@const marks = markCounts(c)}
  {@const snip = split.words ? snippets.get(c.id) : null}
  <li>
    <a class="card" href={itemHref(c.id)} onclick={(e) => openItem(e, c.id)} data-testid="codex-card">
      <span class="thumb">
        {#if c.hero}
          <Picture hex={c.hero.hex} alt={c.hero.caption ?? c.hero.name} width={400} fit="cover" />
        {:else}
          <span class="tile" aria-hidden="true"><Icon name="codex" /><span>{typeWord(c.type)}</span></span>
        {/if}
        {#if isUnchecked(c)}<span class="flag" title="An agent changed this page since you last read it">Not checked</span>{/if}
      </span>
      <span class="cbody">
        <span class="cid">{c.id} · {areaWords(c.area)}</span>
        <span class="ctitle">{c.title ?? c.id}</span>
        {#if snip}<span class="snip">{plainPreview(snip)}</span>{/if}
        <span class="cmeta">
          {#if c.pinned}<span class="pinned" data-testid="codex-pinned">Pinned</span>{/if}
          {#if c.changed_since_pin}<span data-testid="codex-changed-since-pin">changed since you pinned it, by {c.changed_since_pin}</span>{/if}
          {#each marks as m (m.m)}
            <span class="dot" data-mark={m.m} title={`${MARK[m.m].word}: ${m.n}`}><span class="sr">{MARK[m.m].word}</span>{m.n}</span>
          {/each}
          {#if differ(c)}<span class="dot" data-mark="differ" title="Sources differ">Sources differ</span>{/if}
          {#if c.photos > 0}<span>{c.photos} {c.photos === 1 ? 'photo' : 'photos'}</span>{/if}
          {#if c.pdfs > 0}<span>{c.pdfs} PDF</span>{/if}
          <span class="when">{day.format(c.updated)}</span>
        </span>
      </span>
    </a>
  </li>
{/snippet}

<div class="codex">
  <header class="head">
    <h1 id="codex-h" bind:this={heading} tabindex="-1">Codex</h1>
    {#if data}<p class="dim">{data.count} {data.count === 1 ? 'page' : 'pages'}</p>{/if}
  </header>

  <form class="search" role="search" onsubmit={(e) => e.preventDefault()}>
    <label>
      <span class="sr">Search the Codex</span>
      <input type="search" bind:value={keep.q} maxlength="300" autocomplete="off" spellcheck="false" placeholder="Search: words, CDX-12, area:solar, tag:eg4, claim:disputed, has:pdf" />
    </label>
  </form>

  {#if failed}
    <p class="problem" role="alert">The Codex could not be loaded. Check the connection and try again.</p>
  {:else if data === null}
    <p class="dim" role="status">Loading the Codex.</p>
  {:else}
    {#if unchecked || differN || disputed || data.waiting_files || data.removed_files || loose}
      <section class="needs" aria-labelledby="needs-h">
        <h2 id="needs-h" class="group">Needs a look</h2>
        <div class="needrow">
          {#if unchecked}
            <button type="button" class="need" onclick={() => onlyHas('unchecked')}><strong>{unchecked}</strong> not checked by you</button>
          {/if}
          {#if differN}
            <button type="button" class="need amber" onclick={() => onlyHas('differ')}><strong>{differN}</strong> where sources differ</button>
          {/if}
          {#if disputed}
            <button type="button" class="need amber" onclick={() => (clearAll(), (keep.q = 'claim:disputed'))}><strong>{disputed}</strong> with a disputed fact</button>
          {/if}
          <!-- kept while the list is open, so the last forget leaves a way to close it -->
          {#if data.waiting_files || data.removed_files || loose}
            <button type="button" class="need" aria-expanded={loose} onclick={() => (loose = !loose)}>
              {#if !data.waiting_files && data.removed_files}
                <strong>{data.removed_files}</strong> {data.removed_files === 1 ? 'file' : 'files'} from removed things
              {:else}
                <strong>{data.waiting_files}</strong> {data.waiting_files === 1 ? 'file waits' : 'files wait'} for a page
              {/if}
            </button>
          {/if}
        </div>
      </section>
    {/if}

    {#if loose}<LooseFiles onchanged={() => (again += 1)} />{/if}

    <!-- a phone: the areas as a row of chips, the facets folded -->
    <div class="narrow">
      <div class="achips" role="group" aria-label="Areas">
        <button type="button" class="chip" aria-pressed={!keep.area} onclick={() => (keep.area = '')}>All</button>
        {#each tree as n (n.path)}
          <button type="button" class="chip" aria-pressed={keep.area === n.path} onclick={() => (keep.area = keep.area === n.path ? '' : n.path)}>{n.name} <span class="n">{n.n}</span></button>
        {/each}
      </div>
      <details class="fold">
        <summary>Filters{facetHas.length || keep.type || keep.tag ? ' (on)' : ''}</summary>
        {@render facets()}
      </details>
    </div>

    <div class="cols">
      <aside class="side" aria-label="Areas and filters">
        <h2 class="group">Areas</h2>
        <ul class="tree">
          <li>
            <button type="button" class="area" aria-pressed={!keep.area} onclick={() => (keep.area = '')}><span class="aname">All areas</span><span class="n">{searched.filter((c) => pass(c, 'area')).length}</span></button>
          </li>
          {#each tree as n (n.path)}{@render node(n, 0)}{/each}
        </ul>
        <h2 class="group">Filters</h2>
        {@render facets()}
      </aside>

      <section class="main" aria-labelledby="cards-h" aria-busy={loading}>
        <div class="chead">
          <h2 id="cards-h" class="group">
            {#if narrowed}{shown.length} {shown.length === 1 ? 'page' : 'pages'}{:else}Recently changed{/if}
          </h2>
          {#if narrowed}<button type="button" class="btn btn-quiet" onclick={clearAll}>Clear</button>{/if}
        </div>
        {#if data.search?.ignored?.length}
          <p class="dim">Not understood, left out: {data.search.ignored.join(', ')}</p>
        {/if}
        {#if split.words && data.search && data.search.count > data.search.hits.length}
          <p class="dim">The best {data.search.hits.length} of {data.search.count} matches. Add words to narrow it.</p>
        {/if}
        {#if all.length === 0}
          <section class="empty"><p>The Codex has no pages yet. Agents add them as they write up devices, manuals and jobs.</p></section>
        {:else if shown.length === 0}
          <section class="empty"><p>Nothing matches. Try other words, or clear the filters.</p></section>
        {:else}
          <ul class="cards">
            {#each shown as c (c.id)}{@render card(c)}{/each}
          </ul>
        {/if}
      </section>
    </div>
  {/if}
</div>

<style>
  .codex {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    min-width: 0;
  }

  .head {
    display: flex;
    align-items: baseline;
    gap: var(--sp-3);
  }

  .head p {
    margin: 0;
  }

  h1:focus {
    outline: none;
  }

  .dim {
    color: var(--text-dim);
    margin: 0;
  }

  .problem {
    color: var(--needs);
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .search label {
    display: block;
  }

  .search input {
    width: 100%;
    min-height: 52px;
    font-size: 18px;
    padding: var(--sp-2) var(--sp-4);
    color: var(--text);
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    font-family: inherit;
  }

  .group {
    margin: 0;
    font-size: var(--fs-s);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-dim);
  }

  .needs {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .needrow {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .need {
    min-height: 44px;
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    color: var(--text);
    font-size: var(--fs-s);
    text-align: start;
    cursor: pointer;
  }

  .need strong {
    color: var(--live);
    margin-inline-end: var(--sp-1);
  }

  .need.amber {
    border-color: var(--needs);
  }

  .need.amber strong {
    color: var(--needs);
  }

  .chip {
    min-height: 44px;
    padding: 0 var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: 999px;
    background: transparent;
    color: var(--text-dim);
    font-size: var(--fs-s);
    cursor: pointer;
    white-space: nowrap;
  }

  .chip[aria-pressed='true'] {
    border-color: var(--live);
    color: var(--live);
    background: var(--live-soft);
  }

  .chip:disabled {
    cursor: default;
  }

  .n {
    color: var(--text-faint);
    font-variant-numeric: tabular-nums;
  }

  .fh {
    margin: var(--sp-2) 0 0;
    font-size: var(--fs-xs);
    color: var(--text-dim);
    font-weight: 600;
  }

  .fgroup {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-4);
  }

  .side {
    display: none;
  }

  .narrow {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    min-width: 0;
  }

  .achips {
    display: flex;
    gap: var(--sp-2);
    overflow-x: auto;
    padding-bottom: var(--sp-1);
    scrollbar-width: none;
  }

  .fold summary {
    min-height: 44px;
    display: flex;
    align-items: center;
    color: var(--text-dim);
    cursor: pointer;
  }

  .fold[open] {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  @media (min-width: 900px) {
    .cols {
      grid-template-columns: minmax(14rem, 17rem) minmax(0, 1fr);
      align-items: start;
    }

    .side {
      display: flex;
      flex-direction: column;
      gap: var(--sp-2);
      position: sticky;
      top: var(--sp-4);
      padding: var(--sp-3);
      border: 1px solid var(--line);
      border-radius: var(--radius);
      background: var(--ink-2);
    }

    .side .group + .fgroup,
    .side .tree + .group {
      margin-top: var(--sp-2);
    }

    .narrow {
      display: none;
    }
  }

  .tree,
  .tree ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .area {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-2);
    width: 100%;
    min-height: 36px;
    padding: var(--sp-1) var(--sp-2);
    border: 0;
    border-inline-start: 3px solid transparent;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text);
    font-size: var(--fs-s);
    text-align: start;
    cursor: pointer;
  }

  .area:hover {
    background: var(--ink-3);
  }

  .area[aria-pressed='true'] {
    background: var(--ink-3);
    border-inline-start-color: var(--live);
    color: var(--live);
  }

  .aname {
    overflow-wrap: anywhere;
  }

  .main {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  .chead {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    min-height: 44px;
  }

  .empty {
    padding: var(--sp-5);
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
    color: var(--text-dim);
    text-align: center;
  }

  .pinned {
    color: var(--live);
    font-weight: 600;
  }

  .cards {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--sp-3);
  }

  @media (min-width: 640px) {
    .cards {
      grid-template-columns: repeat(auto-fill, minmax(13.5rem, 1fr));
    }
  }

  .card {
    display: flex;
    flex-direction: column;
    height: 100%;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    color: var(--text);
    text-decoration: none;
  }

  .card:hover {
    border-color: var(--line-strong);
    background: var(--ink-3);
  }

  .card:focus-visible {
    outline: 2px solid var(--live);
    outline-offset: 2px;
  }

  .thumb {
    position: relative;
    display: block;
    aspect-ratio: 4 / 3;
    background: var(--ink-3);
    overflow: hidden;
  }

  .tile {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--sp-1);
    height: 100%;
    color: var(--text-faint);
    font-size: var(--fs-xs);
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }

  .tile :global(svg) {
    width: 2.25rem;
    height: 2.25rem;
  }

  .flag {
    position: absolute;
    top: var(--sp-2);
    left: var(--sp-2);
    padding: 1px var(--sp-2);
    border: 1px solid var(--needs);
    border-radius: 5px;
    background: rgb(0 0 0 / 0.65);
    color: var(--needs);
    font-size: var(--fs-xs);
    font-weight: 600;
  }

  .cbody {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2) var(--sp-3) var(--sp-3);
    min-width: 0;
  }

  .cid {
    color: var(--text-dim);
    font-size: var(--fs-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ctitle {
    font-weight: 650;
    line-height: 1.3;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .snip {
    color: var(--text-dim);
    font-size: var(--fs-xs);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .cmeta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1) var(--sp-2);
    margin-top: var(--sp-1);
    color: var(--text-dim);
    font-size: var(--fs-xs);
  }

  .when {
    margin-inline-start: auto;
  }

  /* the mark dots: colour, glyph and a count (the word is there for a screen reader and the title) */
  .dot {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 0 var(--sp-1);
    border: 1px solid var(--line-strong);
    border-radius: 5px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .dot[data-mark='source-says'] {
    color: #b7c0cf;
    border-color: rgb(154 164 181 / 0.35);
  }

  .dot[data-mark='source-says']::before {
    content: '▤';
  }

  .dot[data-mark='flynn-saw'] {
    color: var(--up);
    border-color: var(--up);
  }

  .dot[data-mark='flynn-saw']::before {
    content: '◉';
  }

  .dot[data-mark='tested'] {
    color: var(--live);
    border-color: var(--live);
  }

  .dot[data-mark='tested']::before {
    content: '✓';
  }

  .dot[data-mark='disputed'] {
    color: var(--needs);
    border-color: var(--needs);
  }

  .dot[data-mark='disputed']::before {
    content: '⚠';
  }

  .dot[data-mark='differ'] {
    color: var(--needs);
    border: 1px dashed var(--needs);
  }

  .dot[data-mark='differ']::before {
    content: '≠';
  }
</style>
