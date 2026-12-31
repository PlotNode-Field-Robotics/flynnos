<script lang="ts">
  // The asset list (FT-2012): picture, name, type, place and state of every
  // asset, with search, filters and a sort. Everything comes from
  // GET /api/v1/assets; when it cannot be read the screen says so and keeps
  // the last answer marked out of date (RL-16).
  import { onMount, untrack } from 'svelte';
  import AssetForm from '../lib/AssetForm.svelte';
  import { assetWord, getAssets, NO_FILTER, placeName, shownAssets, type AssetFilter, type AssetsResponse } from '../lib/assetList';
  import { blobHref } from '../lib/item';
  import { status } from '../lib/status.svelte';

  let data = $state<AssetsResponse | null>(null);
  let failed = $state(false);
  let loading = $state(true);
  const filter = $state<AssetFilter>({ ...NO_FILTER });
  let adding = $state(false);

  // the newest answer wins: an older, slower one never overwrites it
  let seq = 0;

  async function load() {
    const mine = ++seq;
    loading = true;
    try {
      const r = await getAssets();
      if (mine !== seq) return;
      data = r;
      failed = false;
    } catch {
      // a 401 already sent the person to sign-in (api.ts); anything else is shown
      if (mine === seq) failed = true;
    } finally {
      if (mine === seq) loading = false;
    }
  }

  onMount(() => {
    void load();
    const onVisible = () => {
      if (document.visibilityState === 'visible') void load();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => document.removeEventListener('visibilitychange', onVisible);
  });

  // a change notice on the stream: look again shortly (one look for a burst)
  // no connection marks the list out of date at once; coming back reads it
  // again (a plain flag: the effect must not depend on what load() reads)
  let cut = false;
  $effect(() => {
    if (status.reach === 'down') cut = true;
    else if (cut && status.reach === 'up') {
      cut = false;
      untrack(() => void load());
    }
  });
  const stale = $derived(failed || status.reach === 'down');

  $effect(() => {
    const s = status.lastSeq;
    if (s === null) return;
    const t = setTimeout(() => void load(), 800);
    return () => clearTimeout(t);
  });

  const rows = $derived(data ? shownAssets(data, filter) : []);
  const waiting = $derived(data ? data.assets.filter((a) => a.waiting) : []);
</script>

<div class="page">
  <div class="head">
    <h1>Assets</h1>
    {#if data && !adding}
      <button class="btn btn-primary" type="button" onclick={() => (adding = true)}>Add asset</button>
    {/if}
  </div>

  {#if stale}
    <div class="stale" role="alert" data-testid="stale">
      <p>{data ? 'Cannot read the latest. This list is out of date.' : 'Cannot load your assets. Nothing is shown because nothing has been read.'}</p>
      <button class="btn" type="button" onclick={() => void load()} disabled={loading}>Try again</button>
    </div>
  {/if}

  {#if data && adding}
    <AssetForm {data} onclose={() => (adding = false)} onsaved={() => void load()} />
  {/if}

  {#if !data}
    {#if !failed}<p class="hint" role="status">Loading</p>{/if}
  {:else if data.total === 0}
    <p class="quiet" data-testid="no-assets">There are no assets yet.</p>
  {:else}
    <div class="filters">
      <input type="search" aria-label="Search assets" placeholder="Search name, make, place, tag" bind:value={filter.words} />
      <select aria-label="Type" bind:value={filter.type}>
        <option value="">All types</option>
        {#each data.types as t (t)}<option value={t}>{assetWord(t)}</option>{/each}
      </select>
      <select aria-label="Lifecycle" bind:value={filter.lifecycle}>
        <option value="">Any lifecycle</option>
        {#each data.lifecycles as l (l)}<option value={l}>{assetWord(l)}</option>{/each}
      </select>
      {#if data.places.length > 0}
        <select aria-label="Place" bind:value={filter.place}>
          <option value="">Any place</option>
          {#each data.places as p (p.id)}<option value={p.id}>{placeName(data.places, p.id)}</option>{/each}
        </select>
      {/if}
      <select aria-label="Confirmed" bind:value={filter.confirm}>
        <option value="">All but ignored</option>
        <option value="confirmed">Confirmed</option>
        <option value="unconfirmed">Not confirmed</option>
        <option value="ignored">Ignored</option>
      </select>
      <select aria-label="Sort by" bind:value={filter.sort}>
        <option value="name">Sort: name</option>
        <option value="updated">Sort: last change</option>
        <option value="type">Sort: type</option>
        <option value="place">Sort: place</option>
      </select>
    </div>

    {#if waiting.length > 0}
      <section class="waiting" aria-label="Waiting for your confirm">
        <h2>Waiting for your confirm ({waiting.length})</h2>
        <ul>
          {#each waiting as a (a.id)}
            <li><a href={`/i/${a.id}`}>{a.name ?? a.id} <span class="mono">{a.id}</span></a></li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if data.total > data.assets.length}
      <p class="hint" data-testid="cut">Showing the newest {data.assets.length} of {data.total}. Search and filters cover only those.</p>
    {/if}
    {#if (data.places_total ?? 0) > data.places.length}
      <p class="hint" data-testid="places-cut">
        Only {data.places.length} of {data.places_total} places are listed. The others show as their id and cannot be picked here.
      </p>
    {/if}
    <p class="hint" role="status" data-testid="count">
      {rows.length} of {data.total} asset{data.total === 1 ? '' : 's'}
    </p>

    <ul class="list" data-testid="asset-list">
      {#each rows as a (a.id)}
        <li data-asset={a.id}>
          <a href={`/i/${a.id}`}>
            <span class="thumb">
              {#if a.picture}<img src={blobHref(a.picture)} alt="" loading="lazy" />{/if}
            </span>
            <span class="words">
              <span class="name">{a.name ?? a.id}</span>
              <span class="meta">
                {[a.type && assetWord(a.type), [a.make, a.model].filter(Boolean).join(' '), a.place && placeName(data.places, a.place)]
                  .filter(Boolean)
                  .join(' · ')}
              </span>
              <span class="chips">
                <span class="mono">{a.id}</span>
                {#if a.confirm === 'unconfirmed'}<span class="chip warn">Not confirmed</span>{/if}
                {#if a.confirm === 'ignored'}<span class="chip">Ignored</span>{/if}
                {#if a.lifecycle && a.lifecycle !== 'in_service'}<span class="chip">{assetWord(a.lifecycle)}</span>{/if}
              </span>
            </span>
          </a>
        </li>
      {/each}
    </ul>
    {#if rows.length === 0}<p class="quiet">No asset matches.</p>{/if}
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }

  .waiting {
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    border: 1px solid var(--needs);
  }

  .waiting a {
    display: inline-block;
    min-height: 44px;
  }

  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
  }

  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .stale {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    border: 1px solid var(--needs);
    background: var(--ink-2);
    color: var(--needs);
  }

  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .filters input,
  .filters select {
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
  }

  .filters input {
    flex: 1 1 16rem;
  }

  .filters select {
    flex: 1 1 9rem;
    max-width: 100%;
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(20rem, 100%), 1fr));
    gap: var(--sp-2);
  }

  .list a {
    display: flex;
    gap: var(--sp-3);
    height: 100%;
    padding: var(--sp-2);
    border-radius: var(--radius);
    border: 1px solid var(--line);
    background: var(--ink-2);
    color: inherit;
  }

  .thumb {
    flex: none;
    width: 72px;
    height: 72px;
    border-radius: var(--radius-s);
    background: var(--ink-3);
    overflow: hidden;
  }

  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .words {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .name {
    font-weight: 600;
  }

  .meta,
  .chips {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .chip {
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    padding: 0 var(--sp-2);
  }

  .chip.warn {
    border-color: var(--needs);
    color: var(--needs);
  }
</style>
