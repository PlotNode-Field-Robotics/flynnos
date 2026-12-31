<script lang="ts">
  // A comment's words as typed, with ids and addresses as links (lib/comment.ts, FT-2010).
  import { commentParts } from './comment';
  import Linked from './Linked.svelte';

  let { source }: { source: string } = $props();
  const parts = $derived(commentParts(source));
</script>

<!-- one line: the box keeps every space, so one between the tags would show -->
<div class="said">{#each parts as p, i (i)}{#if p.t === 'code'}<code>{p.text}</code>{:else if p.t === 'pre'}<pre>{p.text}</pre>{:else if p.t === 'strong'}<strong><Linked text={p.text} /></strong>{:else if p.t === 'link'}<a href={p.href} rel="noopener noreferrer">{p.text}</a>{#if p.host}<span class="host">{` (${p.host})`}</span>{/if}{:else}<Linked text={p.text} />{/if}{/each}</div>

<style>
  .said {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  code,
  pre {
    font-family: var(--font-mono);
    font-size: 0.92em;
    background: var(--ink-3);
    border-radius: 4px;
  }

  code {
    padding: 0 var(--sp-1);
  }

  pre {
    margin: var(--sp-1) 0;
    padding: var(--sp-2) var(--sp-3);
    overflow-x: auto;
  }

  .host {
    color: var(--text-dim);
  }
</style>
