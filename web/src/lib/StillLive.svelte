<script lang="ts">
  // A rule says it replaces others that are still live (FT-483). Confirming
  // never retires: each one is retired on its own page, with its own check.
  import type { ReplacesLive } from './proposal';
  import { itemHref, openItem } from './router.svelte';

  let { of, replaces }: { of: string; replaces: ReplacesLive } = $props();
</script>

<section class="still" aria-label="Still live beside {of}" data-testid="still-live">
  {#each replaces.ids as id (id)}
    <p>{of} says it replaces {id}, which is still live.</p>
    {#if replaces.in_effect}
      <a href={itemHref(id)} onclick={(e) => openItem(e, id)}>Retire {id}</a>
    {:else}
      <p>{of} takes effect at the switch-over. Retire {id} after that.</p>
    {/if}
  {/each}
</section>

<style>
  .still {
    padding: var(--sp-2) var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    min-width: 0;
  }

  a {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
  }
</style>
