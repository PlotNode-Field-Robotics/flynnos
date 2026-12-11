<script lang="ts">
  // Settings (FT-541): its own page, like Home Assistant's, and the one home
  // of every setting (FT-541 audit) except Profile's own (appearance and how
  // the side menu sits). The list opens Profile, menu editing and Security,
  // and holds the "Show me" switch (the top bar shows Claude's pointer only
  // while a show is in play, so this is where following is turned back on).
  // Under it: the start page and the Home tiles. All kept on this device.
  import { onMount } from 'svelte';
  import { follow, pause, resume } from '../lib/follow.svelte';
  import { refreshTiles, tiles } from '../lib/homeTiles.svelte';
  import { STARTABLE, navigate, type ViewId } from '../lib/router.svelte';
  import { shell } from '../lib/shell.svelte';
  import { setStart, start } from '../lib/startPage.svelte';
  import { WIDGETS, extraWidgets, isOn, setWidget } from '../lib/widgets.svelte';

  // which Home Assistant tiles the server has set up (to say "Not set up" for the rest)
  onMount(() => void refreshTiles());

  const list = $derived([...WIDGETS, ...extraWidgets(tiles.data?.tiles ?? [])]);
  function setUp(w: (typeof WIDGETS)[number]): boolean | null {
    if (w.source === 'arcade' || w.source === 'portal') return true;
    if (!tiles.data) return null;
    if (w.source === 'ha-link') return tiles.data.configured;
    return tiles.data.tiles.some((t) => t.id === w.tile);
  }

  function editMenu() {
    shell.editing = true;
    // on a phone the menu is a drawer: open it so the editing is in view
    if (matchMedia('(max-width: 869.98px)').matches || shell.layout === 'hidden') shell.drawer = true;
  }
</script>

<div class="page">
  <h1>Settings</h1>
  <ul class="list">
    <li>
      <button type="button" onclick={() => navigate('profile')}>
        <span>Profile</span>
        <span class="hint">Appearance (theme, text size, motion), how the side menu sits, and the way to Security</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={editMenu}>
        <span>Edit the side menu</span>
        <span class="hint">Reorder or hide places; kept on this device</span>
      </button>
    </li>
    <li>
      <button
        type="button"
        aria-pressed={follow.following}
        data-testid="follow-switch"
        onclick={() => (follow.paused ? resume() : pause())}
      >
        <span>Follow Claude ("Show me"): {follow.paused ? 'Off' : 'On'}</span>
        <span class="hint">Claude may put a page on this tab; the pointer at the top right says when, and stops it</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('security')}>
        <span>Security</span>
        <span class="hint">Passkeys, signed-in devices, agent tokens, sign out</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('more')}>
        <span>All screens</span>
        <span class="hint">Every place in FlynnOS on one page, this build, and install</span>
      </button>
    </li>
  </ul>

  <section class="sec" aria-labelledby="start-sec-h">
    <h2 id="start-sec-h">Start page</h2>
    <p class="hint">Kept on this device only. Each device keeps its own.</p>
    <label class="group" for="start-select">
      <span class="sr-only">Start page</span>
      <select
        id="start-select"
        class="pick"
        data-start-select
        value={start.view}
        onchange={(e) => setStart(e.currentTarget.value as ViewId)}
      >
        {#each STARTABLE as s (s.id)}
          <option value={s.id}>{s.label}</option>
        {/each}
      </select>
    </label>
  </section>

  <section class="sec" aria-labelledby="widgets-h">
    <h2 id="widgets-h">Home tiles</h2>
    <p class="hint">
      Small tiles at the top of Home, all off until you turn them on. Kept on this device only. A tile whose source is not set up
      says so and shows no value.
    </p>
    <ul class="switches">
      {#each list as w (w.id)}
        {@const up = setUp(w)}
        <li>
          <label class="switch">
            <input
              type="checkbox"
              data-widget-switch={w.id}
              checked={isOn(w.id)}
              onchange={(e) => setWidget(w.id, e.currentTarget.checked)}
            />
            <span class="name">{w.name}</span>
            {#if up === false}<span class="hint">Not set up</span>{/if}
          </label>
        </li>
      {/each}
    </ul>
  </section>

</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .list {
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

  .list button {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    width: 100%;
    min-height: 56px;
    padding: var(--sp-3) var(--sp-4);
    background: transparent;
    border: 0;
    text-align: left;
  }

  .list button:hover {
    background: var(--ink-3);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .sec {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 60ch;
  }

  .group {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .name {
    font-weight: 600;
  }

  .pick {
    min-height: 44px;
    max-width: 20rem;
    padding: var(--sp-2) var(--sp-3);
  }

  .switches {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  .switch {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    min-height: 44px;
    padding: var(--sp-2) var(--sp-4);
    cursor: pointer;
  }

  .switch input {
    width: 24px;
    height: 24px;
    flex: none;
    accent-color: var(--live);
  }
</style>
