<script lang="ts">
  // Home's line for assets that wait for the owner's confirm (FT-2012). It
  // reads the Assets screen's own list; when that cannot be read it says so,
  // never that nothing waits (RL-16).
  import { onMount } from 'svelte';
  import { getAssets } from './assetList';
  import { hrefFor, linkClick } from './router.svelte';
  import { status } from './status.svelte';

  let waiting = $state<number | null>(null);
  let failed = $state(false);
  let seq = 0;

  async function load() {
    const mine = ++seq;
    try {
      const r = await getAssets();
      if (mine !== seq) return;
      waiting = r.assets.filter((a) => a.waiting).length;
      failed = false;
    } catch {
      if (mine === seq) failed = true;
    }
  }

  onMount(() => void load());

  // a change notice on the stream: look again shortly (one look for a burst)
  $effect(() => {
    if (status.lastSeq === null) return;
    const t = setTimeout(() => void load(), 800);
    return () => clearTimeout(t);
  });
</script>

{#if failed}
  <p class="hint">Cannot check whether any asset waits for your confirm.</p>
{:else if waiting}
  <p class="needs" data-testid="assets-waiting">
    <a href={hrefFor('assets')} onclick={(e) => linkClick(e, 'assets')}>
      {waiting === 1 ? '1 asset waits' : `${waiting} assets wait`} for your confirm
    </a>
  </p>
{/if}

<style>
  .needs a {
    display: inline-block;
    min-height: 44px;
    color: var(--needs);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
