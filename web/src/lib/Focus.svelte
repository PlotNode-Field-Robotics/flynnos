<script lang="ts">
  // Focus (FT-2022): what matters now, on Home. His own open tickets, what
  // needs him (the same rows and count as the brief), what is being worked on
  // and what is blocked or waiting. The server works out each group from the
  // ticket lanes; nothing is decided here. The full list is one tap away. The
  // ticket list has no filter for "made by me", so that group has no link.
  import { proposalWords, RULES_HASH } from './proposal';
  import { hrefFor, itemHref, openItem } from './router.svelte';
  import { showRules } from './showRules.svelte';
  import type { DigestResponse } from './types';

  let { digest }: { digest: DigestResponse } = $props();

  const SHOWN = 5;
  const LIST = '/views?kind=task';

  const groups = $derived(
    digest.focus
      ? [
          { key: 'asks', label: 'Your asks', group: digest.focus.asks, lane: '' },
          { key: 'needs', label: 'Needs you', group: { total: digest.needs_flynn.total, rows: digest.needs_flynn.rows.filter((r) => !r.cleared) }, lane: 'needs' },
          { key: 'doing', label: 'In progress', group: digest.focus.doing, lane: 'progress' },
          { key: 'waiting', label: 'Blocked or waiting', group: digest.focus.waiting, lane: 'waiting' },
        ]
      : [],
  );
</script>

{#if digest.focus}
  <section aria-labelledby="h-focus" class="focus">
    <h2 id="h-focus">Focus</h2>
    {#each groups as g (g.key)}
      <div class="group" data-focus={g.key}>
        <h3>{g.label} <span class="n">{g.group.total + (g.key === 'needs' && digest.proposals ? 1 : 0)}</span></h3>
        {#if g.group.total === 0 && !(g.key === 'needs' && digest.proposals)}
          <p class="hint">Nothing here.</p>
        {:else}
          <ul>
            {#if g.key === 'needs' && digest.proposals}
              <li><a href={hrefFor('home') + RULES_HASH} onclick={showRules}>{proposalWords(digest.proposals)}</a></li>
            {/if}
            {#each g.group.rows.slice(0, SHOWN) as r (r.id)}
              <li>
                <a href={itemHref(r.id)} onclick={(e) => openItem(e, r.id)}><span class="mono">{r.id}</span> {r.title ?? ''}</a>
              </li>
            {/each}
          </ul>
          {#if g.group.total > Math.min(SHOWN, g.group.rows.length)}
            {@const more = g.group.total - Math.min(SHOWN, g.group.rows.length)}
            {#if g.lane}
              <a class="more" href={`${LIST}&lane=${g.lane}`}>And {more} more</a>
            {:else}
              <p class="hint">And {more} more.</p>
            {/if}
          {/if}
        {/if}
      </div>
    {/each}
    <a class="more" href={LIST}>All tickets</a>
  </section>
{/if}

<style>
  .focus {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .group {
    padding: var(--sp-2) var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  h3 {
    font-size: var(--fs-s);
  }

  .n {
    color: var(--text-dim);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  li a,
  .more {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
    overflow-wrap: anywhere;
  }

  /* an id is one word: never "FT-" on one line and the number on the next */
  .mono {
    flex: none;
    white-space: nowrap;
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
