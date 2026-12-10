<script lang="ts">
  // The index: every screen as a plain card, built from the router's own list
  // (SCREENS), so a new screen shows up here without being added twice.
  import { SCREENS, linkClick } from '../lib/router.svelte';
  import { setStart, start } from '../lib/startPage.svelte';
</script>

<div class="page">
  <h1>All screens</h1>
  <ul class="cards" role="list" aria-label="Screens">
    {#each SCREENS as s (s.id)}
      <li class="card">
        <a class="open" href={s.href} data-screen={s.id} onclick={(e) => linkClick(e, s.id)}>
          <span class="name">{s.label}</span>
          <span class="hint">{s.hint}</span>
        </a>
        <button
          type="button"
          class="pin"
          data-start-pin={s.id}
          aria-pressed={start.view === s.id}
          aria-label={`${start.view === s.id ? 'Start page' : 'Make start'}: ${s.label}`}
          onclick={() => setStart(s.id)}
        >
          {start.view === s.id ? 'Start page' : 'Make start'}
        </button>
      </li>
    {/each}
  </ul>
  <p class="hint">The start page is the screen this device opens on. It is kept on this device only.</p>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .cards {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(15rem, 1fr));
    gap: var(--sp-3);
  }

  .card {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    overflow: hidden;
  }

  .open {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 64px;
    padding: var(--sp-3) var(--sp-4);
  }

  .open:hover {
    background: var(--ink-3);
  }

  .name {
    font-weight: 600;
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .pin {
    min-height: 44px;
    min-width: 44px;
    padding: var(--sp-2) var(--sp-4);
    border: 0;
    border-top: 1px solid var(--line);
    background: transparent;
    text-align: left;
    color: var(--text-dim);
  }

  .pin:hover {
    background: var(--ink-3);
  }

  .pin[aria-pressed='true'] {
    color: var(--text);
    background: var(--live-soft);
    box-shadow: inset 0 0 0 1px var(--live);
  }
</style>
