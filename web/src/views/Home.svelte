<script lang="ts">
  // Home shows only what is true right now: whether the door answers, who is
  // signed in, which build this is. No sample numbers, nothing that moves
  // unless a real value moved (RL-16).
  import Empty from '../lib/Empty.svelte';
  import { buildId, status } from '../lib/status.svelte';
  import Tiles from '../lib/Tiles.svelte'; // MOUNT POINT (Tiles, FT-261): see below

  const door = $derived(
    status.reach === 'up'
      ? { tone: 'up', text: 'Answering' }
      : status.reach === 'down'
        ? { tone: 'down', text: 'Not reachable' }
        : { tone: 'none', text: 'Checking' },
  );

  const who = $derived(
    status.auth === 'signed_in'
      ? { tone: 'up', text: 'Signed in' }
      : status.auth === 'signed_out'
        ? { tone: 'needs', text: 'Not signed in' }
        : { tone: 'none', text: 'Unknown' },
  );
</script>

<div class="home-grid">
  <div class="page">
    <h1>Home</h1>
    <!-- MOUNT POINT (FT-261): the Home Assistant tiles row. Move it where Home wants it. -->
    <Tiles />
    <ul class="tiles">
      <li class="tile" data-tone={door.tone}>
        <span class="label">The door</span>
        <span class="value">{door.text}</span>
      </li>
      <li class="tile" data-tone={who.tone}>
        <span class="label">Sign-in</span>
        <span class="value">{who.text}</span>
      </li>
      <li class="tile" data-tone="none">
        <span class="label">This build</span>
        <span class="value mono">{buildId}</span>
      </li>
    </ul>
    <Empty
      title="Nothing else to show yet"
      why="Your day appears here when the data routes are built. Until then this page shows only the state of the door and of your sign-in."
    />
  </div>
</div>

<style>
  .home-grid {
    min-height: 100%;
    /* the faint grid is Home only */
    background-image:
      linear-gradient(rgb(255 255 255 / 0.035) 1px, transparent 1px),
      linear-gradient(90deg, rgb(255 255 255 / 0.035) 1px, transparent 1px);
    background-size: 40px 40px;
  }

  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }

  .tiles {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: var(--sp-3);
  }

  .tile {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-left-width: 3px;
  }

  .tile[data-tone='up'] {
    border-left-color: var(--up);
  }

  .tile[data-tone='down'] {
    border-left-color: var(--down);
  }

  .tile[data-tone='needs'] {
    border-left-color: var(--needs);
  }

  .label {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .value {
    font-size: var(--fs-l);
    font-weight: 600;
  }

  .tile[data-tone='up'] .value {
    color: var(--up);
  }

  .tile[data-tone='down'] .value {
    color: var(--down);
  }

  .tile[data-tone='needs'] .value {
    color: var(--needs);
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-m);
    overflow-wrap: anywhere;
  }
</style>
