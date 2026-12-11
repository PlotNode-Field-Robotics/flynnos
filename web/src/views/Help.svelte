<script lang="ts">
  // Help: the GEM pages, read only. A list grouped by kind with a filter box,
  // and one page drawn as Markdown by the same safe reader the Codex article
  // uses (lib/markdown.ts): no HTML is built from the text. The page is in the
  // address (?p=kind/name) so back, reload and a shared link work.
  import { onMount } from 'svelte';
  import Markdown from '../lib/Markdown.svelte';
  import { ApiFailure } from '../lib/api';
  import { navigateHref } from '../lib/router.svelte';
  import {
    fetchGemList,
    fetchGemPage,
    filterRows,
    groupByKind,
    parsePageParam,
    type GemList,
    type GemPage,
  } from '../lib/gem';

  let list = $state<GemList | null>(null);
  let listFailed = $state(false);
  let text = $state('');
  let open = $state(parsePageParam(location.search));
  let page = $state<GemPage | null>(null);
  let pageState = $state<'idle' | 'loading' | 'missing' | 'failed'>('idle');

  const groups = $derived(list ? groupByKind(filterRows(list.pages, text)) : []);
  const shown = $derived(groups.reduce((n, g) => n + g.rows.length, 0));

  async function loadList() {
    listFailed = false;
    try {
      list = await fetchGemList();
    } catch {
      listFailed = true;
    }
  }

  let ac: AbortController | undefined;
  async function loadPage(want: { kind: string; slug: string } | null) {
    ac?.abort();
    page = null;
    if (!want) {
      pageState = 'idle';
      return;
    }
    pageState = 'loading';
    const mine = new AbortController();
    ac = mine;
    try {
      const got = await fetchGemPage(want.kind, want.slug, mine.signal);
      if (mine.signal.aborted) return;
      page = got;
      pageState = 'idle';
    } catch (e) {
      if (mine.signal.aborted) return;
      pageState = e instanceof ApiFailure && e.status === 404 ? 'missing' : 'failed';
    }
  }

  function sync() {
    open = parsePageParam(location.search);
    void loadPage(open);
  }

  function show(kind: string, slug: string, e: MouseEvent) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigateHref(`/help?p=${kind}/${slug}`);
    sync();
  }

  function back(e: MouseEvent) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigateHref('/help');
    sync();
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

<div class="page">
  {#if open}
    <p><a href="/help" class="backlink" onclick={back}>All help pages</a></p>
    {#if pageState === 'loading'}
      <p class="quiet" role="status">Loading the page</p>
    {:else if pageState === 'missing'}
      <h1>No such page</h1>
      <p class="quiet">There is no help page called {open.kind}/{open.slug}.</p>
    {:else if pageState === 'failed'}
      <p class="quiet" role="status">The page is not available right now.</p>
      <button type="button" class="again" onclick={() => sync()}>Try again</button>
    {:else if page}
      <h1>{page.id}</h1>
      <p class="quiet" data-testid="help-meta">{page.kind}: {page.summary}</p>
      <div data-testid="help-body"><Markdown source={page.body} /></div>
      {#if page.truncated}<p class="quiet">This page was cut short.</p>{/if}
    {/if}
  {:else}
    <h1>Help</h1>
    <p class="quiet">What each screen, tool and setting does, from the pages built into this server.</p>
    {#if list === null && !listFailed}
      <p class="quiet" role="status">Loading the help pages</p>
    {:else if listFailed}
      <p class="quiet" role="status">The help pages are not available right now.</p>
      <button type="button" class="again" onclick={() => void loadList()}>Try again</button>
    {:else if list}
      <label class="filter">
        <span>Filter</span>
        <input type="search" bind:value={text} placeholder="a word in a name or summary" autocomplete="off" />
      </label>
      <p class="quiet" role="status" data-testid="help-count">{shown} of {list.pages.length} pages</p>
      {#each groups as g (g.kind)}
        <section aria-labelledby={`k-${g.kind}`} data-kind={g.kind}>
          <h2 id={`k-${g.kind}`}>{g.kind}</h2>
          <ul class="rows">
            {#each g.rows as r (r.slug)}
              <li>
                <a href={`/help?p=${r.kind}/${r.slug}`} onclick={(e) => show(r.kind, r.slug, e)}>
                  <span class="name">{r.id}</span>
                  <span class="hint">{r.summary}</span>
                </a>
              </li>
            {/each}
          </ul>
        </section>
      {:else}
        <p class="quiet">No page matches that filter.</p>
      {/each}
    {/if}
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  .quiet,
  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .filter {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    max-width: 60ch;
  }

  .filter input {
    min-height: 44px;
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    max-width: 60ch;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    overflow: hidden;
  }

  li + li {
    border-top: 1px solid var(--line);
  }

  .rows a {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 44px;
    padding: var(--sp-2) var(--sp-4);
    text-decoration: none;
    color: inherit;
  }

  .rows a:hover {
    background: var(--ink-3);
  }

  .name {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  .backlink {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }

  .again {
    min-height: 44px;
    align-self: flex-start;
  }
</style>
