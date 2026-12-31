<script lang="ts">
  // A proposed rule or procedure on its page (FT-483): the whole text, what it
  // replaces, and Confirm or Reject, each behind a fresh passkey check for
  // exactly the version shown here.
  import { untrack } from 'svelte';
  import ProposalText from './ProposalText.svelte';
  import { confirmProposals, rejectProposal, sayProposal, type Proposal } from './proposal';

  let { proposal, ondone }: { proposal: Proposal; ondone: () => unknown } = $props();

  // what he has read; a newer version waits until he says he has seen it
  let read = $state(untrack(() => proposal.v));
  const changed = $derived(proposal.v !== read);
  let busy = $state(false);
  let said = $state('');

  async function act(what: (p: Proposal) => Promise<unknown>) {
    if (busy || changed) return;
    busy = true;
    said = '';
    try {
      await what($state.snapshot(proposal) as Proposal);
    } catch (e) {
      said = sayProposal(e);
    }
    busy = false;
    await ondone();
  }
</script>

<section class="proposal" aria-label="Proposed, waiting for you" data-testid="proposal">
  <h2>Waiting for your yes</h2>
  <ProposalText {proposal} />
  {#if changed}
    <p role="status">It changed while this page was open. The new text is shown.</p>
    <button type="button" class="btn" onclick={() => (read = proposal.v)}>I have read the new text</button>
  {/if}
  {#if proposal.blocked}<p class="bad" role="alert">{proposal.blocked}</p>{/if}
  <div class="acts">
    <button type="button" class="btn" disabled={busy || changed || !!proposal.blocked} onclick={() => void act((p) => confirmProposals([p]))}>Confirm with Face ID / Touch ID</button>
    {#if proposal.rejectable}
      <button type="button" class="btn btn-quiet" disabled={busy || changed} onclick={() => void act(rejectProposal)}>Reject with Face ID / Touch ID</button>
    {:else}
      <p class="hint">It was confirmed before, so it cannot be rejected here: that would remove the whole record.</p>
    {/if}
  </div>
  {#if said}<p class="bad" role="alert">{said}</p>{/if}
</section>

<style>
  .proposal {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
    min-width: 0;
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .btn {
    min-height: 44px;
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
