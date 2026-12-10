<script lang="ts">
  // The Home tiles: a few allowlisted facts from Home Assistant, drawn here
  // (F-073). Values come from ARCADE, never from Home Assistant directly, and
  // are shown as outside data. A tile with no fresh value is grey and says how
  // long ago it was last heard; with no value at all it says unknown. No
  // number is ever made up (RL-16).
  import { onMount } from 'svelte';
  import { ago, refreshTiles, showValue, startTiles, tiles } from './homeTiles.svelte';
  import type { TileRow } from './types';

  onMount(() => startTiles());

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
</script>

<section class="tiles-row" id="h-tiles" aria-label="Home Assistant tiles">
  {#if tiles.loading}
    <p class="quiet" role="status">Checking tiles</p>
  {:else if tiles.failed && !tiles.data}
    <div class="quiet">
      <p role="status">Tiles are not available right now.</p>
      <button type="button" class="again" onclick={() => void refreshTiles()}>Try again</button>
    </div>
  {:else if tiles.data && !tiles.data.configured}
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
    <ul class="row">
      {#each tiles.data.tiles as t (t.id)}
        {@const s = look(t)}
        <li class="tile" data-state={s} data-ha-tile={t.id}>
          <h2 class="label">{t.label}</h2>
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
      {/each}
    </ul>
    <p class="source">Outside data from Home Assistant.</p>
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

  /* grey: no fresh value. Dimmed, with text that says so, not colour alone. */
  .tile[data-state='stale'],
  .tile[data-state='unknown'] {
    border-left-color: var(--line-strong);
    color: var(--text-faint);
  }

  .tile[data-state='stale'] .value,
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
