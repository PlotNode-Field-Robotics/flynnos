<script lang="ts">
  // An asset's meters (FT-2012): the latest value of each, a new reading, and
  // a new meter. Readings are never changed: a lower value on a counter asks
  // whether the counter started again or the last reading was wrong.
  import { meterWords } from './assets';
  import type { AssetMeter, ItemResponse } from './item';
  import { failText, saveOp } from './ticketEdit';

  let { item, ondone }: { item: ItemResponse; ondone: () => unknown } = $props();

  /** The units and kinds the server takes (crates/flynnos-assets/src/kinds.rs). */
  const UNITS = ['mi', 'km', 'h', 'cycles', '°C', '%', 'V', 'kWh', 'text'];
  const KINDS = ['counter', 'gauge', 'text'];

  let drafts = $state<Record<string, string>>({});
  /** The meter whose new value is below the last one, waiting for why. */
  let lower = $state<string | null>(null);
  let adding = $state(false);
  let name = $state('');
  let unit = $state('h');
  let kind = $state('counter');
  let busy = $state(false);
  let error = $state('');

  const meters = $derived(item.asset!.meters);
  const slug = $derived(name.trim().toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 40));

  async function write(op: Record<string, unknown>): Promise<boolean> {
    busy = true;
    error = '';
    try {
      await saveOp(op, 'recorded on the asset page');
      await ondone();
      return true;
    } catch (err) {
      error = failText(err);
      return false;
    } finally {
      busy = false;
    }
  }

  async function record(m: AssetMeter, why?: 'reset' | 'correct') {
    const text = (drafts[m.name] ?? '').trim();
    if (busy || !text) return;
    const value = m.kind === 'text' ? text : Number(text.replace(/,/g, ''));
    if (typeof value === 'number' && !Number.isFinite(value)) return void (error = 'That is not a number.');
    if (!why && m.kind === 'counter' && typeof m.value === 'number' && (value as number) < m.value) return void (lower = m.name);
    const extra = why === 'reset' ? { reset: true } : why === 'correct' ? { corrects: m.reading } : {};
    if (await write({ op: 'record_meter', asset: item.id, meter: m.name, value, ...extra })) {
      drafts[m.name] = '';
      lower = null;
    }
  }

  async function addMeter(e: SubmitEvent) {
    e.preventDefault();
    if (busy || !slug) return;
    const u = kind === 'text' ? 'text' : unit;
    if (await write({ op: 'add_meter', asset: item.id, name: slug, unit: u, kind })) {
      adding = false;
      name = '';
    }
  }
</script>

<div class="meters" data-testid="asset-meters">
  {#each meters.map((m) => ({ m, said: meterWords(m.name, m.value) })) as { m, said } (m.name)}
    <form
      class="row"
      aria-label={m.name}
      onsubmit={(e) => {
        e.preventDefault();
        void record(m);
      }}
    >
      <span class="what">
        <b>{said.name}</b>
        {said.value}{m.value != null && m.unit !== 'text' ? ` ${m.unit}` : ''}{m.at ? ` · ${m.at.slice(0, 10)}` : ''}
      </span>
      <label>
        <span>New reading</span>
        <input type="text" inputmode={m.kind === 'text' ? 'text' : 'decimal'} aria-label="New reading of {m.name}" autocomplete="off" bind:value={drafts[m.name]} oninput={() => (lower = null)} />
      </label>
      <button class="btn" type="submit" disabled={busy || !(drafts[m.name] ?? '').trim()}>Record</button>
      {#if lower === m.name}
        <p class="ask" role="alert">
          That is lower than the last reading.
          <button class="btn" type="button" disabled={busy} onclick={() => void record(m, 'reset')}>The counter was reset</button>
          <button class="btn" type="button" disabled={busy} onclick={() => void record(m, 'correct')}>The last reading was wrong</button>
        </p>
      {/if}
    </form>
  {/each}

  {#if adding}
    <form class="row" aria-label="Add a meter" onsubmit={addMeter}>
      <label><span>Meter name</span><input type="text" maxlength="40" autocomplete="off" placeholder="odometer" bind:value={name} /></label>
      <label><span>Kind</span><select bind:value={kind}>{#each KINDS as k (k)}<option value={k}>{k}</option>{/each}</select></label>
      {#if kind !== 'text'}
        <label><span>Unit</span><select bind:value={unit}>{#each UNITS.filter((u) => u !== 'text') as u (u)}<option value={u}>{u}</option>{/each}</select></label>
      {/if}
      <button class="btn btn-primary" type="submit" disabled={busy || !slug}>Add</button>
      <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (adding = false)}>Cancel</button>
    </form>
  {:else}
    <button class="btn" type="button" onclick={() => (adding = true)}>Add a meter</button>
  {/if}
  {#if error}<p class="ask" role="alert">{error}</p>{/if}
</div>

<style>
  .meters {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-2);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--sp-2);
  }

  .what {
    min-width: 12rem;
    align-self: center;
  }

  label {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  select,
  input {
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    color: var(--text);
    font-size: var(--fs-m);
  }

  .ask {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    color: var(--needs);
  }
</style>
