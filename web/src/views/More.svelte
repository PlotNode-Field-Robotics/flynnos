<script lang="ts">
  import { MOTIONS, SIZES, THEMES, appearance, setMotion, setSize, setTheme } from '../lib/appearance.svelte';
  import { SCREENS, navigate, type ViewId } from '../lib/router.svelte';
  import { setStart, start } from '../lib/startPage.svelte';
  import { onMount } from 'svelte';
  import { refreshTiles, tiles } from '../lib/homeTiles.svelte';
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
</script>

<div class="page">
  <h1>More</h1>
  <ul class="list">
    <li>
      <button type="button" data-action="nav.index" onclick={() => navigate('index')}>
        <span>All screens</span>
        <span class="hint">Every place in FlynnOS on one page</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('work')}>
        <span>Work</span>
        <span class="hint">Who is working on what, what waits on Flynn, blocked, next, due</span>
      </button>
    </li>
    <li>
      <button type="button" data-action="nav.review" onclick={() => navigate('review')}>
        <span>Review</span>
        <span class="hint">Unconfirmed guesses and proposals: swipe to confirm, reject or ask</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('loops')}>
        <span>Checkpoints and open loops</span>
        <span class="hint">Where each project stands and what is still owed</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('views')}>
        <span>Views</span>
        <span class="hint">Items of one kind as a list or a table</span>
      </button>
    </li>
    <li>
      <button type="button" data-action="nav.security" onclick={() => navigate('security')}>
        <span>Security</span>
        <span class="hint">Passkeys, signed-in devices, agent tokens, sign out</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('changes')}>
        <span>Recent changes</span>
        <span class="hint">Who changed what, and undo a change</span>
      </button>
      <button type="button" onclick={() => navigate('decisions')}>
        <span>Decisions</span>
        <span class="hint">What Flynn decided, in his words, and what replaced what</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('github')}>
        <span>GitHub</span>
        <span class="hint">Open pull requests, runs and red branches (read only)</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('help')}>
        <span>Help</span>
        <span class="hint">What each screen, tool and setting does</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('more', 'build')}>
        <span>This build</span>
        <span class="hint">Version, server and update state</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('more', 'install')}>
        <span>Install on a device</span>
        <span class="hint">Add FlynnOS to a home screen</span>
      </button>
    </li>
  </ul>

  <section class="appearance" aria-labelledby="start-sec-h">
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
        {#each SCREENS as s (s.id)}
          <option value={s.id}>{s.label}</option>
        {/each}
      </select>
    </label>
  </section>

  <section class="appearance" aria-labelledby="widgets-h">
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

  <section class="appearance" aria-labelledby="appearance-h">
    <h2 id="appearance-h">Appearance</h2>
    <p class="hint">Kept on this device only. Each device keeps its own.</p>

    <div class="group" role="group" aria-labelledby="theme-h">
      <h3 id="theme-h">Theme</h3>
      <div class="choices themes">
        {#each THEMES as t (t.id)}
          <button
            type="button"
            class="choice"
            data-theme-choice={t.id}
            aria-pressed={appearance.theme === t.id}
            onclick={() => setTheme(t.id)}
          >
            <span class="name">{t.name}</span>
            <span class="hint">{t.note}</span>
          </button>
        {/each}
      </div>
    </div>

    <div class="group" role="group" aria-labelledby="size-h">
      <h3 id="size-h">Text size</h3>
      <div class="choices sizes">
        {#each SIZES as z (z.id)}
          <button
            type="button"
            class="choice size"
            data-size-choice={z.id}
            aria-pressed={appearance.size === z.id}
            onclick={() => setSize(z.id)}
          >
            {z.name}
          </button>
        {/each}
      </div>
      <p class="sample">Sample: the quick brown fox jumps over the lazy dog.</p>
    </div>

    <div class="group" role="group" aria-labelledby="motion-h">
      <h3 id="motion-h">Motion</h3>
      <div class="choices sizes">
        {#each MOTIONS as m (m.id)}
          <button
            type="button"
            class="choice size"
            data-motion-choice={m.id}
            aria-pressed={appearance.motion === m.id}
            onclick={() => setMotion(m.id)}
          >
            {m.name}
          </button>
        {/each}
      </div>
    </div>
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

  .appearance {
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

  h3 {
    margin: 0;
    font-size: var(--fs-m);
    font-weight: 600;
  }

  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .choice {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    min-height: 44px;
    min-width: 44px;
    padding: var(--sp-2) var(--sp-4);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    text-align: left;
  }

  .themes .choice {
    flex: 1 1 14rem;
  }

  .choice:hover {
    border-color: var(--live);
  }

  .choice[aria-pressed='true'] {
    border-color: var(--live);
    background: var(--live-soft);
    box-shadow: inset 0 0 0 1px var(--live);
  }

  .size {
    align-items: center;
    justify-content: center;
    font-weight: 600;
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

  .sample {
    margin: 0;
    color: var(--text-dim);
  }
</style>
