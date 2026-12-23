<script lang="ts">
  // Record text with its ticket ids, decision ids and web addresses as links
  // (FT-1677); everything else is shown as the characters it is.
  import { linkParts } from './linkify';
  import { itemHref, openItem } from './router.svelte';

  let { text }: { text: string } = $props();
  const parts = $derived(linkParts(text));
</script>

<!-- one line: a space between the tags would be a space in the text -->
{#each parts as p, i (i)}{#if p.id}<a href={itemHref(p.id)} onclick={(e) => openItem(e, p.id!)}>{p.text}</a>{:else if p.href}<a href={p.href} rel="noopener noreferrer">{p.text}</a>{:else}{p.text}{/if}{/each}
