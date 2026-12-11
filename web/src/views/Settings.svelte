<script lang="ts">
  // Settings (FT-541): its own page, like Home Assistant's. Each line opens
  // the place that holds those settings, except "Show me", which is a switch:
  // the top bar shows Claude's pointer only while a show is in play, so this
  // is where following is turned back on (kept on this device).
  import { follow, pause, resume } from '../lib/follow.svelte';
  import { navigate } from '../lib/router.svelte';
  import { shell } from '../lib/shell.svelte';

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
        <span class="hint">Theme, how the side menu sits, and the way to Security</span>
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
        <span>Build, install, start page and appearance</span>
        <span class="hint">This build, adding FlynnOS to a home screen, Home tiles, text size and motion</span>
      </button>
    </li>
    <li>
      <button type="button" onclick={() => navigate('index')}>
        <span>All screens</span>
        <span class="hint">Every place in FlynnOS on one page</span>
      </button>
    </li>
  </ul>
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
</style>
