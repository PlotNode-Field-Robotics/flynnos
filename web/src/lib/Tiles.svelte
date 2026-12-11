<script lang="ts">
  // The Home widgets: a few small tiles at the top, each one only if it is
  // turned on (More, Home tiles; all off by default, kept on this device).
  // Values come from ARCADE only: Home Assistant tiles from /tiles (allowlisted,
  // outside data, F-073), ARCADE and Portal from the health strip. A widget
  // with no source says "Not set up"; a tile with no fresh value is grey and
  // says how long ago it was last heard; with no value at all it says unknown.
  // No number is ever made up (RL-16).
  import { onMount } from 'svelte';
  import { ago, refreshTiles, showValue, startTiles, tiles } from './homeTiles.svelte';
  import { navigate } from './router.svelte';
  import { status } from './status.svelte';
  import type { HealthStrip, TileRow } from './types';
  import { WIDGETS, extraWidgets, followWidgets, isOn, type WidgetDef } from './widgets.svelte';

  let { health, healthFailed }: { health: HealthStrip | null; healthFailed: boolean } = $props();

  // asking is not tied to what is on: the Line reads the same answer
  onMount(() => {
    const stop = startTiles();
    const follow = followWidgets();
    return () => {
      stop();
      follow();
    };
  });

  // The server's answer is what is known; when the last ask failed, the
  // answer is old by however long ago it worked, so every tile is grey.
  const offlineAge = $derived(
    tiles.failed && tiles.okAt !== null ? (tiles.now - tiles.okAt) / 1000 : null,
  );

  function look(t: TileRow): 'fresh' | 'stale' | 'unknown' {
    if (t.state === 'unknown') return 'unknown';
    return tiles.failed ? 'stale' : t.state;
  }

  function note(t: TileRow): string {
    const s = look(t);
    if (s === 'unknown') return 'No value yet';
    if (s === 'fresh') return '';
    const server = t.age_s ?? 0;
    return `Last heard ${ago(server + (offlineAge ?? 0))}`;
  }

  const defs = $derived<WidgetDef[]>(
    [...WIDGETS, ...extraWidgets(tiles.data?.tiles ?? [])].filter((w) => isOn(w.id)),
  );
  const usesHa = $derived(defs.some((w) => w.source === 'ha-tile' || w.source === 'ha-link'));
  const haKnown = $derived(Boolean(tiles.data?.configured));

  const ARCADE_WORD = { up: 'Up', needs: 'Needs a look', stale: 'Stale', unknown: 'No readings yet' } as const;
  const ARCADE_LOOK = { up: 'fresh', needs: 'warn', stale: 'stale', unknown: 'unknown' } as const;

  const tileOf = (w: WidgetDef) => tiles.data?.tiles.find((t) => t.id === w.tile) ?? null;

  const door = $derived(
    status.reach === 'up'
      ? { look: 'fresh', text: 'Answering' }
      : status.reach === 'down'
        ? { look: 'down', text: 'Not reachable' }
        : { look: 'unknown', text: 'Checking' },
  );

  const haLink = $derived.by(() => {
    const d = tiles.data;
    if (!d) return { look: 'unknown', text: tiles.loading ? 'Checking' : 'Not available', note: '' };
    if (!d.configured) return { look: 'none', text: 'Not set up', note: '' };
    if (tiles.failed) return { look: 'stale', text: 'Not reachable', note: `Last heard ${ago(offlineAge ?? 0)}` };
    if (d.link === 'up') return { look: 'fresh', text: 'Up', note: '' };
    if (d.link === 'connecting') return { look: 'unknown', text: 'Connecting', note: '' };
    return { look: 'stale', text: 'Not answering', note: d.heard_ms ? `Last heard ${ago((d.now_ms - d.heard_ms) / 1000)}` : '' };
  });
</script>

<section class="tiles-row" id="h-tiles" aria-label="Home tiles">
  {#if defs.length === 0}
    <p class="quiet">
      No tiles are on.
      <button type="button" class="again" onclick={() => navigate('settings')}>Choose tiles</button>
    </p>
  {:else}
    {#if usesHa}
      {#if tiles.loading}
        <p class="quiet" role="status">Checking tiles</p>
      {:else if tiles.failed && !tiles.data}
        <div class="quiet">
          <p role="status">Tiles are not available right now.</p>
          <button type="button" class="again" onclick={() => void refreshTiles()}>Try again</button>
        </div>
      {:else if tiles.data && !haKnown}
        <p class="quiet">No Home Assistant tiles are set up.</p>
      {:else if tiles.data}
        {#if tiles.failed}
          <div class="quiet" role="status">
            <p>Cannot reach the server. These are the last values, as of {ago(offlineAge ?? 0)}.</p>
            <button type="button" class="again" onclick={() => void refreshTiles()}>Try again</button>
          </div>
        {:else if tiles.data.link !== 'up'}
          <p class="quiet" role="status" data-link={tiles.data.link}>
            {tiles.data.link === 'connecting'
              ? 'Connecting to Home Assistant.'
              : 'Home Assistant is not answering. Values below are the last ones heard.'}
          </p>
        {/if}
      {/if}
    {/if}
    <ul class="row">
      {#each defs as w (w.id)}
        {#if w.source === 'ha-tile'}
          {@const t = tileOf(w)}
          {#if t}
            {@const s = look(t)}
            <li class="tile" data-state={s} data-ha-tile={t.id} data-widget={w.id}>
              <h2 class="label">{w.name}</h2>
              <ul class="facts">
                {#each t.entities as e (e.id)}
                  <li>
                    <span class="name">{e.label}</span>
                    {#if e.state !== null && (e.status === 'ok' || e.status === 'stale')}
                      <span class="value">{showValue(e.state)}{#if e.unit}<span class="unit"> {e.unit}</span>{/if}</span>
                    {:else}
                      <span class="value none">{e.status === 'unavailable' ? 'Unavailable' : 'Unknown'}</span>
                    {/if}
                  </li>
                {/each}
              </ul>
              {#if note(t)}
                <p class="age">{s === 'stale' ? 'Old. ' : ''}{note(t)}</p>
              {/if}
            </li>
          {:else}
            <li class="tile" data-state="none" data-widget={w.id}>
              <h2 class="label">{w.name}</h2>
              <p class="value none">{tiles.data ? 'Not set up' : tiles.loading ? 'Checking' : 'Not available'}</p>
            </li>
          {/if}
        {:else if w.source === 'ha-link'}
          <li class="tile" data-state={haLink.look} data-widget={w.id}>
            <h2 class="label">{w.name}</h2>
            <p class="value" class:none={haLink.look === 'none'}>{haLink.text}</p>
            {#if haLink.note}<p class="age">{haLink.note}</p>{/if}
          </li>
        {:else if w.source === 'arcade'}
          {@const a = health?.arcade}
          <li class="tile" data-state={a ? (healthFailed ? 'stale' : ARCADE_LOOK[a.state]) : 'unknown'} data-widget={w.id}>
            <h2 class="label">{w.name}</h2>
            <p class="value">{a ? ARCADE_WORD[a.state] : healthFailed ? 'Not available' : 'Checking'}</p>
            {#if a && healthFailed}<p class="age">Old. Could not refresh just now.</p>
            {:else if a?.why[0]}<p class="age">{a.why[0]}</p>{:else if a?.age_s != null}<p class="age">Read {ago(a.age_s)}</p>{/if}
          </li>
        {:else if w.source === 'portal'}
          <li class="tile" data-state={door.look} data-widget={w.id}>
            <h2 class="label">{w.name}</h2>
            <p class="value">{door.text}</p>
            {#if health}<p class="age">Server {health.portal.server}</p>{/if}
          </li>
        {/if}
      {/each}
    </ul>
    {#if usesHa && haKnown}
      <p class="source">Outside data from Home Assistant.</p>
    {/if}
  {/if}
</section>

<style>
  .tiles-row {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .row {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
    gap: var(--sp-3);
  }

  .tile {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-4);
    min-height: 44px;
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-left-width: 3px;
  }

  .tile[data-state='fresh'] {
    border-left-color: var(--up);
  }

  .tile[data-state='warn'] {
    border-left-color: var(--needs);
  }

  .tile[data-state='warn'] .value {
    color: var(--needs);
  }

  .tile[data-state='down'] {
    border-left-color: var(--down);
  }

  .tile[data-state='down'] .value {
    color: var(--down);
  }

  /* grey: no fresh value. Dimmed, with text that says so, not colour alone. */
  .tile[data-state='stale'],
  .tile[data-state='none'],
  .tile[data-state='unknown'] {
    border-left-color: var(--line-strong);
    color: var(--text-faint);
  }

  .tile[data-state='stale'] .value,
  .tile[data-state='none'] .value,
  .tile[data-state='unknown'] .value {
    color: var(--text-faint);
  }

  .label {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
    font-weight: 500;
  }

  .facts {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .facts li {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: var(--sp-3);
  }

  .name {
    font-size: var(--fs-s);
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }

  .value {
    font-size: var(--fs-l);
    font-weight: 600;
    text-align: right;
    overflow-wrap: anywhere;
  }

  .value.none {
    font-size: var(--fs-m);
    font-weight: 500;
  }

  .unit {
    font-size: var(--fs-s);
    font-weight: 400;
    color: var(--text-dim);
  }

  p.value {
    margin: 0;
  }

  .age {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .quiet {
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .quiet p {
    margin: 0;
  }

  .source {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-faint);
  }

  .again {
    min-height: 44px;
    min-width: 44px;
    padding: 0 var(--sp-4);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
</style>
