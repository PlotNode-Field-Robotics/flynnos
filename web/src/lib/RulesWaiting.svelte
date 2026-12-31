<script lang="ts">
  // "Rules waiting for you" on Home (FT-483): each proposed rule in full, and
  // any of them confirmed on one passkey check, bound to the ids and versions
  // ticked. A procedure has files to read, so it is confirmed on its page.
  import ProposalText from './ProposalText.svelte';
  import { confirmProposals, sayProposal, type Proposal, type Proposals } from './proposal';
  import { itemHref, openItem } from './router.svelte';
  import { rulesAsked } from './showRules.svelte';

  let { proposals, ondone, onconfirmed }: { proposals: Proposals; ondone: () => unknown; onconfirmed: (list: Proposal[]) => void } = $props();

  /** Ticked: id -> the version that was on screen. A newer one is not ticked. */
  let ticked = $state<Record<string, string>>({});
  let busy = $state(false);
  let said = $state('');

  const can = $derived(proposals.rules.filter((r) => !r.blocked));
  const chosen = $derived(can.filter((r) => ticked[r.id] === r.v));

  let block = $state<HTMLElement>();
  $effect(() => {
    if (!rulesAsked.on || !block) return;
    rulesAsked.on = false;
    block.scrollIntoView({ block: 'start' });
    block.focus({ preventScroll: true });
  });

  function tick(r: Proposal, on: boolean) {
    if (on) ticked[r.id] = r.v;
    else delete ticked[r.id];
  }

  async function confirm() {
    if (busy || chosen.length === 0) return;
    busy = true;
    said = '';
    try {
      const list = $state.snapshot(chosen) as Proposal[];
      await confirmProposals(list);
      onconfirmed(list);
      ticked = {};
    } catch (e) {
      said = sayProposal(e);
    }
    busy = false;
    await ondone();
  }
</script>

<section class="rules" aria-labelledby="h-rules" tabindex="-1" bind:this={block}>
  <h2 id="h-rules">Rules waiting for you <span class="n">{proposals.total}</span></h2>
  {#each proposals.rules as r (r.id)}
    <div class="row" data-rule={r.id}>
      <label>
        <input type="checkbox" disabled={busy || !!r.blocked} checked={ticked[r.id] === r.v} onchange={(e) => tick(r, e.currentTarget.checked)} />
        <span>Confirm {r.id}</span>
      </label>
      <ProposalText proposal={r} />
      {#if r.blocked}<p class="bad">{r.blocked}</p>{/if}
      <a class="open" href={itemHref(r.id)} onclick={(e) => openItem(e, r.id)}>Open {r.id}</a>
    </div>
  {/each}
  {#each proposals.procedures as p (p.id)}
    <a class="open" href={itemHref(p.id)} onclick={(e) => openItem(e, p.id)}>{p.id} {p.name} version {p.version}: read and confirm</a>
  {/each}
  {#if can.length > 0}
    <button type="button" class="btn" disabled={busy || chosen.length === 0} onclick={() => void confirm()}>Confirm {chosen.length} with Face ID / Touch ID</button>
  {/if}
  {#if said}<p class="bad" role="alert">{said}</p>{/if}
</section>

<style>
  .rules {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    min-width: 0;
    /* a link here lands with the heading below the sticky top bar (FT-2010) */
    scroll-margin-top: calc(var(--safe-t) + var(--top-h) + var(--sp-2));
  }

  .row {
    padding: var(--sp-2) var(--sp-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--ink-2);
  }

  label,
  .open {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 44px;
  }

  input {
    width: 22px;
    height: 22px;
  }

  .btn {
    min-height: 44px;
  }

  .n {
    color: var(--text-dim);
  }
</style>
