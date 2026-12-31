<script lang="ts">
  // Serial, plate and VIN of one asset, shown after Face ID or Touch ID
  // (FT-2012). They leave the screen when the page is hidden or left, or the
  // asset changes, and are never stored. An asset that waits is checked here:
  // look at the values, then confirm with a second touch, or say one is wrong.
  import { reveal, type Hidden } from './assetProof';
  import { asOwner } from './auth';
  import type { ItemResponse } from './item';
  import { failText } from './ticketEdit';

  let { item, onwrong, onconfirmed }: { item: ItemResponse; onwrong: () => void; onconfirmed: () => unknown } = $props();

  const waiting = $derived(!!item.asset?.waiting);
  let wrong = $state(false);

  let shown = $state.raw<{ v: string; row: Hidden } | null>(null);
  let busy = $state(false);
  let error = $state('');

  const row = $derived(shown && shown.v === item.v ? shown.row : null);
  const values = $derived(
    row ? ([['Serial number', row.serial], ['Licence plate', row.plate], ['VIN', row.vin]] as const).filter(([, v]) => !!v) : [],
  );

  // how often the page was hidden: values asked for before that are dropped
  let hides = 0;

  $effect(() => {
    const hide = () => {
      if (document.visibilityState !== 'hidden') return;
      hides += 1;
      shown = null;
    };
    document.addEventListener('visibilitychange', hide);
    return () => document.removeEventListener('visibilitychange', hide);
  });

  /** A second touch, for the version whose values are on screen. */
  async function confirmIt() {
    if (busy || !shown || shown.v !== item.v) return;
    busy = true;
    error = '';
    try {
      await asOwner({ op: 'confirm', id: item.id, expected_version: shown.v }, 'confirmed on the asset page');
      shown = null;
      wrong = false;
      await onconfirmed();
    } catch (err) {
      if (err instanceof DOMException) error = 'The passkey check did not finish, so nothing was confirmed.';
      else error = failText(err);
    } finally {
      busy = false;
    }
  }

  async function show() {
    if (busy) return;
    busy = true;
    error = '';
    const v = item.v;
    const at = hides;
    try {
      const [got] = await reveal([{ id: item.id, version: v }]);
      if (hides !== at || document.visibilityState === 'hidden') return;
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
  {#if waiting}
    <p class="bad">Waiting for your confirm. Check what this page says, then the hidden values.</p>
  {/if}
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
    {#if waiting}
      <div class="acts">
        <button class="btn btn-primary" type="button" disabled={busy} onclick={() => void confirmIt()}>Confirm</button>
        <button
          class="btn"
          type="button"
          disabled={busy}
          onclick={() => {
            wrong = true;
            onwrong();
          }}>This is wrong</button
        >
      </div>
    {/if}
    <button class="btn" type="button" onclick={() => (shown = null)}>Hide</button>
  {:else}
    <button class="btn" class:btn-primary={waiting} type="button" disabled={busy} onclick={() => void show()}>
      {waiting ? 'Check and confirm' : 'Show serial, plate and VIN'}
    </button>
  {/if}
  {#if wrong && waiting}<p>Type the right value in the form and save. It stays unconfirmed until you confirm it.</p>{/if}
  {#if error}<p class="bad" role="alert">{error}</p>{/if}
</div>

<style>
  .secrets {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-2);
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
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
