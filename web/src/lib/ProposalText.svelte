<script lang="ts">
  // The full text of a proposed rule or procedure and what it replaces
  // (FT-483). Shown as text, never as HTML: what is read is what is stored.
  import { itemHref, openItem } from './router.svelte';
  import type { Proposal, ProposalFile } from './proposal';

  let { proposal }: { proposal: Proposal } = $props();
</script>

{#snippet files(list: ProposalFile[])}
  {#each list as f (f.path)}
    <p class="mono">{f.path}</p>
    {#if f.problem}<p class="bad">{f.problem}</p>{/if}
    {#if f.text !== null}<pre>{f.text}</pre>{/if}
  {/each}
{/snippet}

<p class="meta">
  <span class="mono">{proposal.id}</span>
  {#if proposal.kind === 'rule'}{proposal.code} · {proposal.strength} · scope {proposal.scope}{:else}{proposal.name} version {proposal.version}{/if}
  · {proposal.v}
</p>
{#if proposal.kind === 'rule'}
  <p class="full" data-testid="proposal-text">{proposal.text}</p>
  {#if proposal.decisions?.length}<p class="meta">From {proposal.decisions.join(', ')}. {proposal.sources}</p>{/if}
  {#if proposal.earlier_text}
    <h3>Before the edit</h3>
    <p class="full">{proposal.earlier_text}</p>
  {/if}
{:else}
  <p class="meta mono">{proposal.digest}</p>
  {@render files(proposal.files ?? [])}
{/if}
{#if proposal.replaces.length}
  <h3>What it replaces</h3>
  {#each proposal.replaces as old (old.id)}
    <p><a href={itemHref(old.id)} onclick={(e) => openItem(e, old.id)} class="mono">{old.id}</a> ({old.state})</p>
    {#if old.text}<p class="full">{old.text}</p>{/if}
    {#if old.files}{@render files(old.files)}{/if}
  {/each}
{/if}

<style>
  .full,
  pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    margin: 0;
  }

  pre {
    font-size: var(--fs-s);
  }

  .meta {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }
</style>
