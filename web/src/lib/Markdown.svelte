<script lang="ts">
  // Markdown text drawn as plain elements by lib/markdown.ts, the same safe
  // reader the Codex article uses: no HTML is built from the text, and a link
  // is kept only when its address is http, https or one of our own pages.
  import { blocks, type Span } from './markdown';

  let { source }: { source: string } = $props();
  const list = $derived(blocks(source));
</script>

{#snippet spans(items: Span[])}
  {#each items as s, i (i)}
    {#if s.t === 'code'}<code>{s.text}</code>
    {:else if s.t === 'strong'}<strong>{s.text}</strong>
    {:else if s.t === 'em'}<em>{s.text}</em>
    {:else if s.t === 'link'}<a href={s.href} rel="noopener noreferrer">{s.text}</a>
    {:else}{s.text}{/if}
  {/each}
{/snippet}

<div class="md">
  {#each list as b, i (i)}
    {#if b.t === 'h'}
      {#if b.level === 1}<h2>{@render spans(b.spans)}</h2>
      {:else if b.level === 2}<h3>{@render spans(b.spans)}</h3>
      {:else}<h4>{@render spans(b.spans)}</h4>{/if}
    {:else if b.t === 'p'}<p>{@render spans(b.spans)}</p>
    {:else if b.t === 'ul'}<ul>{#each b.items as it, j (j)}<li>{@render spans(it)}</li>{/each}</ul>
    {:else if b.t === 'ol'}<ol>{#each b.items as it, j (j)}<li>{@render spans(it)}</li>{/each}</ol>
    {:else if b.t === 'quote'}<blockquote>{@render spans(b.spans)}</blockquote>
    {:else}<pre>{b.text}</pre>{/if}
  {/each}
</div>

<style>
  .md {
    width: 100%;
    max-width: 640px;
    font-size: var(--fs-m);
    line-height: 1.6;
    overflow-wrap: anywhere;
  }

  .md :global(h2),
  .md :global(h3),
  .md :global(h4) {
    margin: var(--sp-4) 0 var(--sp-2);
  }

  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(blockquote),
  .md :global(pre) {
    margin: 0 0 var(--sp-3);
  }

  .md :global(ul),
  .md :global(ol) {
    padding-left: var(--sp-5);
  }

  .md :global(blockquote) {
    padding-left: var(--sp-3);
    border-left: 2px solid var(--line-strong);
    color: var(--text-dim);
  }

  .md :global(pre) {
    padding: var(--sp-3);
    border-radius: var(--radius-s);
    background: var(--ink-2);
    border: 1px solid var(--line);
    overflow-x: auto;
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    white-space: pre;
  }

  .md :global(code) {
    font-family: var(--font-mono);
    font-size: 0.92em;
    padding: 0 var(--sp-1);
    border-radius: 4px;
    background: var(--ink-3);
  }
</style>
