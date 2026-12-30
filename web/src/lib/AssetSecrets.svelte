<script lang="ts">
  // Serial, plate and VIN of one asset, shown after Face ID or Touch ID
  // (FT-2012). They leave the screen when the page is hidden or left, or the
  // asset changes, and are never stored.
  import { reveal, type Hidden } from './assetProof';
  import type { ItemResponse } from './item';
  import { failText } from './ticketEdit';

  let { item }: { item: ItemResponse } = $props();

  let shown = $state.raw<{ v: string; row: Hidden } | null>(null);
  let busy = $state(false);
  let error = $state('');

  const row = $derived(shown && shown.v === item.v ? shown.row : null);
  const values = $derived(
    row ? ([['Serial number', row.serial], ['Licence plate', row.plate], ['VIN', row.vin]] as const).filter(([, v]) => !!v) : [],
  );

  $effect(() => {
    const hide = () => {
      if (document.visibilityState === 'hidden') shown = null;
    };
    document.addEventListener('visibilitychange', hide);
    return () => document.removeEventListener('visibilitychange', hide);
  });

  async function show() {
    if (busy) return;
    busy = true;
    error = '';
    const v = item.v;
    try {
      const [got] = await reveal([{ id: item.id, version: v }]);
      if (!got || got.changed) error = 'This changed since the page read it. Reload and try again.';
      else shown = { v, row: got };
    } catch (err) {
      if (err instanceof DOMException) error = 'The passkey check did not finish, so nothing is shown.';
      else error = failText(err);
    } finally {
      busy = false;
    }
  }
</script>

<div class="secrets" data-testid="asset-secrets">
  {#if row}
    {#if values.length === 0}
      <p>No serial number, plate or VIN is stored.</p>
    {:else}
      <dl>
        {#each values as [label, value] (label)}
          <dt>{label}</dt>
          <dd class="mono">{value}</dd>
        {/each}
      </dl>
    {/if}
    <button class="btn" type="button" onclick={() => (shown = null)}>Hide</button>
  {:else}
    <button class="btn" type="button" disabled={busy} onclick={() => void show()}>Show serial, plate and VIN</button>
  {/if}
  {#if error}<p class="bad" role="alert">{error}</p>{/if}
</div>

<style>
  .secrets {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-2);
  }

  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--sp-1) var(--sp-3);
    margin: 0;
  }

  dt {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .bad {
    color: var(--needs);
  }
</style>
