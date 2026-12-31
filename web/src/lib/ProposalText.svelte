<script lang="ts">
  // The full text of a proposed rule or procedure and what it replaces
  // (FT-483). Shown as text, never as HTML: what is read is what is stored.
  import { itemHref, openItem } from './router.svelte';
  import type { Proposal, ProposalFile } from './proposal';

  let { proposal }: { proposal: Proposal } = $props();

  // a field with no name here is still shown, under its own name
  const LABELS: Record<string, string> = { code: 'Code', strength: 'Strength', scope: 'Scope', decisions: 'From', goes_live: 'Goes live' };
  const PLAIN: Record<string, string> = { on_confirm: 'live as soon as you confirm', on_switch: 'at the switch, not on your yes' };
  const stays = (state: string) => state === 'live' || state === 'confirmed';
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
  {#if proposal.kind === 'procedure'}{proposal.name} version {proposal.version}{/if}
  · {proposal.v}
</p>
{#if proposal.kind === 'rule'}
  <p class="full" data-testid="proposal-text">{proposal.text}</p>
  <dl data-testid="proposal-fields">
    {#each proposal.fields ?? [] as f (f.name)}
      <dt>{LABELS[f.name] ?? f.name.replaceAll('_', ' ')}</dt>
      <dd>{f.name === 'goes_live' ? (PLAIN[f.value] ?? f.value) : f.value}</dd>
    {/each}
  </dl>
  {#if proposal.sources}<p class="meta">{proposal.sources}</p>{/if}
  {#if proposal.earlier_text}
    <h3>Before the edit</h3>
    <p class="full">{proposal.earlier_text}</p>
  {/if}
{:else}
  <p class="meta mono">{proposal.digest}</p>
  <p class="meta">{proposal.focus_on?.length ? `Named in a brief for work on: ${proposal.focus_on.join(', ')}` : 'No brief names it for any kind of work.'}</p>
  {@render files(proposal.files ?? [])}
{/if}
{#if proposal.replaces.length}
  <h3>{proposal.kind === 'rule' ? 'It says it replaces' : 'What it replaces'}</h3>
  {#each proposal.replaces as old (old.id)}
    <p><a href={itemHref(old.id)} onclick={(e) => openItem(e, old.id)} class="mono">{old.id}</a> ({old.state})</p>
    {#if old.text}<p class="full">{old.text}</p>{/if}
    {#if proposal.kind === 'rule' && stays(old.state)}<p class="meta">Your yes does not retire {old.id}. It stays {old.state} beside this one.</p>{/if}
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

  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 0 var(--sp-2);
    margin: 0;
    font-size: var(--fs-s);
  }

  dt {
    color: var(--text-dim);
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .meta {
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }
</style>
