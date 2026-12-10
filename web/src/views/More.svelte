<script lang="ts">
  import { navigate } from '../lib/router.svelte';
</script>

<div class="page">
  <h1>More</h1>
  <ul class="list">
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

  button {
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

  button:hover {
    background: var(--ink-3);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
