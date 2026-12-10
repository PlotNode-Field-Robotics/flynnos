<script lang="ts">
  import { MOTIONS, SIZES, THEMES, appearance, setMotion, setSize, setTheme } from '../lib/appearance.svelte';
  import { SCREENS, navigate, type ViewId } from '../lib/router.svelte';
  import { setStart, start } from '../lib/startPage.svelte';
</script>

<div class="page">
  <h1>More</h1>
  <ul class="list">
    <li>
      <button type="button" onclick={() => navigate('index')}>
        <span>All screens</span>
        <span class="hint">Every place in FlynnOS on one page</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('views')}>
        <span>Views</span>
        <span class="hint">Items of one kind as a list or a table</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('security')}>
        <span>Security</span>
        <span class="hint">Passkeys, signed-in devices, agent tokens, sign out</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('github')}>
        <span>GitHub</span>
        <span class="hint">Open pull requests, runs and red branches (read only)</span>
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

  .sample {
    margin: 0;
    color: var(--text-dim);
  }
</style>
