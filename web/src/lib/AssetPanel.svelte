<script lang="ts">
  // What an asset's page has besides its fields and links (FT-2012): where it
  // is, its meters and devices, a form for every field, and a button that adds
  // photos (on a phone it offers the camera).
  import { assetWord, TYPE_HINTS, asks, amountOf } from './assets';
  import { assetUpdate, formOf, type AssetForm } from './assetEdit';
  import type { ItemResponse } from './item';
  import type { FieldDef } from './registry';
  import { itemHref, openItem } from './router.svelte';
  import { failText, isConflict, saveOp } from './ticketEdit';
  import { addAll, MAX_FILE_MB, pick, type Picked } from './upload';

  let { item, defs, onchanged }: { item: ItemResponse; defs: readonly FieldDef[]; onchanged: () => unknown } = $props();

  let form = $state<AssetForm | null>(null);
  /** The item as the open form started from it: what a change is measured against. */
  let opened: { v: string; form: AssetForm } | null = null;
  let busy = $state(false);
  let note = $state<{ bad: boolean; text: string } | null>(null);
  let files = $state<Picked[]>([]);

  const view = $derived(item.asset!);
  const options = (name: string): string[] => defs.find((d) => d.name === name)?.options ?? [];

  function edit() {
    opened = { v: item.v, form: formOf(item) };
    form = { ...opened.form };
    note = null;
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!form || !opened || busy) return;
    if (!form.name.trim()) return void (note = { bad: true, text: 'Give it a name.' });
    if (form.price.trim() && !amountOf(form.price)) return void (note = { bad: true, text: 'The price is not an amount like 100 or 99.95.' });
    const op = assetUpdate(item.id, opened.v, opened.form, form);
    if (!op) return void (form = null);
    busy = true;
    note = null;
    try {
      await saveOp(op, 'edited on the asset page');
      form = null;
      note = { bad: false, text: 'Saved.' };
      await onchanged();
    } catch (err) {
      if (isConflict(err)) {
        // what was typed stays; the next save is measured against what is there now
        await onchanged();
        opened = { v: item.v, form: formOf(item) };
        note = { bad: true, text: 'This changed since you opened it, so nothing was saved. Check your entries and save again.' };
      } else note = { bad: true, text: failText(err) };
    } finally {
      busy = false;
    }
  }

  async function add(picked: File[]) {
    if (busy || picked.length === 0) return;
    busy = true;
    files = [...files.filter((p) => p.state !== 'done'), ...picked.map(pick)];
    await addAll(item.id, files, 'on the asset page');
    await onchanged();
    busy = false;
  }
</script>

<section class="asset" aria-label="Asset" data-testid="asset-panel">
  <div class="acts">
    {#if !form}<button class="btn btn-primary" type="button" disabled={busy} onclick={edit}>Edit</button>{/if}
    <label class="btn" class:off={busy}>
      Add photos or files
      <input
        class="sr-only"
        type="file"
        multiple
        accept="image/*,application/pdf"
        disabled={busy}
        onchange={(e) => {
          void add([...(e.currentTarget.files ?? [])]);
          e.currentTarget.value = '';
        }}
      />
    </label>
    <span class="hint">At most {MAX_FILE_MB} MB each.</span>
  </div>

  {#each files.filter((p) => p.state !== 'done') as p (p.key)}
    <p class:bad={p.state === 'failed'} role="status">{p.file.name}: {p.state === 'failed' ? p.error : `${p.percent}%`}</p>
  {/each}
  {#if note}<p class:bad={note.bad} role={note.bad ? 'alert' : 'status'}>{note.text}</p>{/if}

  <dl class="facts">
    <dt>Where</dt>
    <dd data-testid="asset-where">
      {#if view.location?.place}
        <a href={itemHref(view.location.place.id)} onclick={(e) => openItem(e, view.location!.place!.id)}>{view.location.place.title ?? view.location.place.id}</a>
      {:else}
        No place yet
      {/if}
    </dd>
    {#each view.meters as m (m.name)}
      <dt>{m.name}</dt>
      <dd>{m.value ?? 'Not read yet'}{m.value != null && m.unit !== 'text' ? ` ${m.unit}` : ''}{m.at ? ` · ${m.at.slice(0, 10)}` : ''}</dd>
    {/each}
    {#if view.devices.length > 0}
      <dt>Device</dt>
      <dd>
        {#each view.devices as d, i (d.id)}{#if i}, {/if}<a href={itemHref(d.id)} onclick={(e) => openItem(e, d.id)}>{d.title ?? d.id}</a>{/each}
      </dd>
    {/if}
  </dl>

  {#if form}
    <form class="form" aria-label="Edit asset" onsubmit={save}>
      <label class="field wide"><span>Name</span><input type="text" maxlength="120" autocomplete="off" bind:value={form.name} /></label>
      <label class="field">
        <span>Type</span>
        <select bind:value={form.type}>
          <option value="">Not set</option>
          {#each options('type') as t (t)}<option value={t}>{assetWord(t)}</option>{/each}
        </select>
        {#if TYPE_HINTS[form.type]}<small>{TYPE_HINTS[form.type]}</small>{/if}
      </label>
      <label class="field">
        <span>Lifecycle</span>
        <select bind:value={form.lifecycle}>
          {#each options('lifecycle') as l (l)}<option value={l}>{assetWord(l)}</option>{/each}
        </select>
      </label>
      <label class="field"><span>Make</span><input type="text" maxlength="100" autocomplete="off" bind:value={form.make} /></label>
      <label class="field"><span>Model</span><input type="text" maxlength="100" autocomplete="off" bind:value={form.model} /></label>
      <label class="field">
        <span>New serial number</span>
        <input type="text" maxlength="100" autocomplete="off" autocapitalize="off" bind:value={form.serial} />
        <small>A stored one is kept hidden. Leave empty to keep it.</small>
      </label>
      {#if asks('plate', form.type)}
        <label class="field">
          <span>New licence plate</span>
          <input type="text" maxlength="20" autocomplete="off" autocapitalize="characters" bind:value={form.plate} />
          <small>A stored one is kept hidden. Leave empty to keep it.</small>
        </label>
      {/if}
      {#if asks('tire_size', form.type)}<label class="field"><span>Tire size</span><input type="text" maxlength="40" autocomplete="off" bind:value={form.tire_size} /></label>{/if}
      {#if asks('fuel', form.type)}<label class="field"><span>Fuel</span><input type="text" maxlength="40" autocomplete="off" bind:value={form.fuel} /></label>{/if}
      {#if asks('battery_profile', form.type)}<label class="field"><span>Battery profile</span><input type="text" maxlength="200" autocomplete="off" bind:value={form.battery_profile} /></label>{/if}
      <label class="field"><span>Bought on</span><input type="date" bind:value={form.purchase_date} /></label>
      <label class="field"><span>Warranty ends</span><input type="date" bind:value={form.warranty_end} /></label>
      <label class="field"><span>Price</span><input type="text" inputmode="decimal" autocomplete="off" bind:value={form.price} /></label>
      <label class="field"><span>Currency</span><input type="text" maxlength="3" autocomplete="off" autocapitalize="characters" bind:value={form.currency} /></label>
      <label class="field wide"><span>Tags, with commas between</span><input type="text" autocomplete="off" autocapitalize="off" bind:value={form.tags} /></label>
      <label class="field wide"><span>Notes</span><textarea rows="4" bind:value={form.notes}></textarea></label>
      <div class="acts wide">
        <button class="btn btn-primary" type="submit" disabled={busy}>{busy ? 'Saving' : 'Save'}</button>
        <button class="btn btn-quiet" type="button" disabled={busy} onclick={() => (form = null)}>Cancel</button>
      </div>
    </form>
  {/if}
</section>

<style>
  .asset {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .off {
    opacity: 0.5;
  }

  .facts {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--sp-1) var(--sp-3);
    margin: 0;
  }

  .facts dt,
  .hint,
  small {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .facts dd {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .form {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(14rem, 100%), 1fr));
    gap: var(--sp-3);
  }

  .wide {
    grid-column: 1 / -1;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    min-width: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  input,
  select,
  textarea {
    min-height: 44px;
    max-width: 100%;
    padding: var(--sp-2) var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    color: var(--text);
    font-size: var(--fs-m);
  }

  .bad {
    color: var(--needs);
  }
</style>
