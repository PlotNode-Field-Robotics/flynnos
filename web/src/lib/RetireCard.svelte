<script lang="ts">
  // Retire a live rule from its page (FT-483): what happens, what replaces it,
  // one more warning for a safety rule, then a fresh passkey check for exactly
  // this rule, the version shown and that replacement.
  import { untrack } from 'svelte';
  import { retireRule, sayRetire, type Retiring } from './proposal';

  let { id, retiring, ondone }: { id: string; retiring: Retiring; ondone: () => unknown } = $props();

  let open = $state(false);
  let by = $state(untrack(() => retiring.by ?? ''));
  /** The warning for a safety rule is on screen, for this choice. */
  let warned = $state(false);
  // what he has read; a newer version waits until he says he has seen it
  let read = $state(untrack(() => retiring.v));
  const changed = $derived(retiring.v !== read);
  const rule = $derived(retiring.rules.find((r) => r.id === by));
  const decision = $derived(retiring.decisions.find((d) => d.id === by));
  const known = $derived(!!rule || !!decision);
  /** How a safety rule gets weaker or narrower with this choice. */
  const weaker = $derived.by(() => {
    if (!retiring.safety) return [];
    if (decision) return [`${by} is a decision, not a rule. Agents are held to rules.`];
    if (!rule) return [];
    const out = [];
    if (rule.strength !== 'safety') out.push(`${by} is weaker: it is a "${rule.strength}" rule, not a safety rule.`);
    if (rule.scope !== 'all' && rule.scope !== retiring.scope) out.push(`${by} is narrower: it covers "${rule.scope}", and ${id} covers "${retiring.scope}".`);
    return out;
  });
  let busy = $state(false);
  let said = $state('');

  function close() {
    open = false;
    warned = false;
    said = '';
  }

  async function go() {
    if (busy || changed || !known) return;
    if (retiring.safety && !warned) {
      warned = true;
      return;
    }
    busy = true;
    said = '';
    try {
      await retireRule(id, read, by);
    } catch (e) {
      said = sayRetire(e);
    }
    busy = false;
    warned = false;
    await ondone();
  }
</script>

<section class="retire" aria-label="Retire this rule" data-testid="retire">
  {#if !open}
    <button type="button" class="btn btn-quiet" onclick={() => (open = true)}>Retire this rule</button>
  {:else}
    <h2>Retire {id}</h2>
    <p>Agents stop following it. The text stays on record.</p>
    <label for="retire-by">What replaces it</label>
    <select id="retire-by" bind:value={by} disabled={busy} onchange={() => (warned = false)}>
      <option value="" disabled>Choose one</option>
      <optgroup label="Live rules">
        {#each retiring.rules as r (r.id)}<option value={r.id}>{r.id} {r.text.slice(0, 60)}</option>{/each}
      </optgroup>
      <optgroup label="Decisions">
        {#each retiring.decisions as d (d.id)}<option value={d.id}>{d.id} {d.title.slice(0, 60)}</option>{/each}
      </optgroup>
    </select>
    {#if retiring.decisions.length === 0}<p>No decision that you decided yourself is on record, so only a live rule can replace it.</p>{/if}
    {#if known}<p class="chosen" data-testid="retire-by-text">{by}: {rule?.text ?? decision?.title}</p>{/if}
    {#if rule}
      <p data-testid="retire-by-label">Live rule, {rule.strength}, scope "{rule.scope}". Written by {rule.by}{rule.confirmed ? ', confirmed by you' : ''}.</p>
      {#if by === retiring.by}<p>Chosen for you because {by}'s own text says it replaces {id}.</p>{/if}
    {:else if decision}
      <p data-testid="retire-by-label">Decided by you. Written by {decision.by}.</p>
    {/if}
    {#each weaker as w (w)}<p class="bad" role="alert">{w}</p>{/each}
    {#if changed}
      <p role="status">This rule changed while the page was open. The new text is shown.</p>
      <button type="button" class="btn" onclick={() => ((read = retiring.v), (warned = false))}>I have read the new text</button>
    {/if}
    {#if warned}
      <p class="bad" role="alert">This is a safety rule. Once it is retired, agents are no longer held to it. Check that {by} really covers it.</p>
    {/if}
    <div class="acts">
      <button type="button" class="btn" disabled={busy || changed || !known} onclick={() => void go()}>
        {#if !retiring.safety}Retire with Face ID / Touch ID{:else if warned}Retire the safety rule with Face ID / Touch ID{:else}Continue{/if}
      </button>
      <button type="button" class="btn btn-quiet" disabled={busy} onclick={close}>Keep it</button>
    </div>
    {#if said}<p class="bad" role="alert">{said}</p>{/if}
  {/if}
</section>

<style>
  .retire {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-2);
    min-width: 0;
  }

  select {
    width: 100%;
    min-width: 0;
    min-height: 44px;
    font-size: 16px;
  }

  .chosen {
    overflow-wrap: anywhere;
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .btn {
    min-height: 44px;
  }
</style>
