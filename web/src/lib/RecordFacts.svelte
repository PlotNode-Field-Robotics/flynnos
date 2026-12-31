<script lang="ts">
  // A record's fields as labelled facts in plain words, with what it is kept by
  // folded under Details. Read only: records are written on their own screens.
  import Linked from './Linked.svelte';
  import Markdown from './Markdown.svelte';
  import { guessKind, type ItemField, type ItemResponse } from './item';
  import { peerOf, plainWord, recordLabel, splitRecord } from './record';
  import { itemHref, openItem } from './router.svelte';

  let { item, fields }: { item: ItemResponse; fields: ItemField[] } = $props();
  const split = $derived(splitRecord(fields));
</script>

{#snippet one(f: ItemField, v: unknown)}
  {@const peer = peerOf(item, v)}
  {#if peer}
    <a href={itemHref(peer.id)} onclick={(e) => openItem(e, peer.id)}>{peer.title}</a>
  {:else if guessKind(f)}
    <span class="guess" data-testid={guessKind(f) === 'guess' ? 'ai-guess' : 'unknown-source'} title="Not confirmed."><Linked text={plainWord(f, v)} /></span>
  {:else}
    <Linked text={plainWord(f, v)} />
  {/if}
{/snippet}

{#snippet rows(list: ItemField[])}
  <dl>
    {#each list as f (f.name)}
      <div class="row" class:long={f.type === 'markdown'}>
        <dt>{recordLabel(f.name)}</dt>
        <dd data-field={f.name} data-prov={f.prov ?? undefined}>
          {#if f.type === 'markdown' && typeof f.value === 'string'}
            <Markdown source={f.value} />
          {:else if Array.isArray(f.value)}
            <ul>
              {#each f.value as v, i (i)}<li>{@render one(f, v)}</li>{/each}
            </ul>
          {:else}
            {@render one(f, f.value)}
          {/if}
        </dd>
      </div>
    {/each}
  </dl>
{/snippet}

<section class="record" aria-label="Fields" data-testid="fields">
  {@render rows(split.facts)}
  {#if split.details.length}
    <details data-testid="record-details">
      <summary>Details</summary>
      {@render rows(split.details)}
    </details>
  {/if}
</section>

<style>
  .record {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  dl {
    margin: 0;
  }

  .row {
    display: grid;
    grid-template-columns: 11rem minmax(0, 1fr);
    gap: var(--sp-1) var(--sp-3);
    padding: var(--sp-2) 0;
    border-bottom: 1px solid var(--line);
  }

  .row.long {
    grid-template-columns: minmax(0, 1fr);
  }

  dt {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .row.long dd {
    white-space: normal;
  }

  ul {
    margin: 0;
    padding-left: 1.2em;
    white-space: normal;
  }

  summary {
    cursor: pointer;
    min-height: 44px;
    display: flex;
    align-items: center;
    color: var(--text-dim);
  }

  .guess {
    text-decoration: underline dotted;
    text-underline-offset: 3px;
    text-decoration-thickness: 1px;
  }

  @media (max-width: 600px) {
    .row {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
