<script lang="ts">
  // Add an asset (FT-2012): photos first, then what it is and where. The
  // asset (with a new place, when asked) is one recorded change; its files are
  // added to it after. "Save and add another" stays here with the type and
  // place kept, for adding many in a row.
  import { tick } from 'svelte';
  import { addOps, emptyDraft } from './addAsset';
  import { placeName, type AssetsResponse } from './assetList';
  import { amountOf, asks, assetWord, TYPE_HINTS } from './assets';
  import { applyOnce } from './bulk';
  import { guardLeave, navigateHref } from './router.svelte';
  import { failText } from './ticketEdit';
  import { addAll, MAX_FILE_MB, pick, type Picked } from './upload';

  let { data, onclose, onsaved }: { data: AssetsResponse; onclose: () => void; onsaved: () => void } = $props();

  let draft = $state(emptyDraft());
  let files = $state<Picked[]>([]);
  let busy = $state(false);
  let error = $state('');
  /** The asset saved last, with the files of it that did not go. */
  let saved = $state<{ id: string; name: string; failed: Picked[] } | null>(null);
  let nameBox = $state<HTMLInputElement>();

  // typed text or picked files: leaving asks first
  const dirty = $derived(files.length > 0 || [draft.name, draft.make, draft.model, draft.serial, draft.plate, draft.vin, draft.notes, draft.price].some((t) => t.trim() !== ''));
  $effect(() => {
    if (!dirty && !busy) return;
    const onLeave = (e: BeforeUnloadEvent) => e.preventDefault();
    addEventListener('beforeunload', onLeave);
    const unguard = guardLeave(() => confirm('Leave this page? What you have not saved is lost.'));
    return () => {
      removeEventListener('beforeunload', onLeave);
      unguard();
    };
  });

  const isHeic = (name: string): boolean => /\.hei[cf]$/i.test(name);

  async function save(another: boolean) {
    if (busy) return;
    error = '';
    if (!draft.name.trim()) {
      error = 'Give it a name.';
      nameBox?.focus();
      return;
    }
    if (draft.price.trim() && !/^[A-Za-z]{3}$/.test(draft.currency.trim())) {
      error = 'A currency is three letters, like USD.';
      return;
    }
    if (draft.price.trim() && !amountOf(draft.price, draft.currency)) {
      error = 'The price is not an amount like 100 or 99.95.';
      return;
    }
    busy = true;
    try {
      const { created } = await applyOnce(addOps(draft), 'added on the Assets screen');
      const ids = Array.isArray(created) ? created.map(String) : [];
      const id = ids.find((x) => x.startsWith('AS-')) ?? '';
      const place = ids.find((x) => x.startsWith('PL-')) ?? (draft.place === 'new' ? '' : draft.place);
      const name = draft.name.trim();
      const mine = files;
      if (id) await addAll(id, mine, 'on the Assets screen');
      const failed = mine.filter((p) => p.state !== 'done');
      onsaved();
      if (id && !another && failed.length === 0) {
        // nothing is unsaved now: empty the form so leaving does not ask
        draft = emptyDraft();
        files = [];
        busy = false;
        await tick();
        navigateHref(`/i/${id}`);
        return;
      }
      saved = { id, name, failed };
      draft = { ...emptyDraft(), type: draft.type, place, currency: draft.currency };
      files = [];
      nameBox?.focus();
    } catch (e) {
      error = failText(e);
    } finally {
      busy = false;
    }
  }

  async function retry() {
    if (!saved || busy) return;
    busy = true;
    const mine = saved.failed;
    for (const p of mine) if (!p.hopeless) p.state = 'waiting';
    await addAll(saved.id, mine, 'on the Assets screen');
    saved = { ...saved, failed: mine.filter((p) => p.state !== 'done') };
    busy = false;
    onsaved();
  }
</script>

<form
  class="form"
  aria-label="Add an asset"
  onsubmit={(e) => {
    e.preventDefault();
    void save(false);
  }}
>
  <h2>Add an asset</h2>

  {#if saved}
    <div class="saved" role="status" data-testid="asset-saved">
      <p>Added <a href={`/i/${saved.id}`}>{saved.id}</a> {saved.name}.</p>
      {#each saved.failed as p (p.key)}
        <p class="bad">{p.file.name} was not added. {p.error}</p>
      {/each}
      {#if saved.failed.some((p) => !p.hopeless)}
        <button class="btn" type="button" disabled={busy} onclick={() => void retry()}>Try the files again</button>
      {/if}
    </div>
  {/if}

  <label class="field wide">
    <span>Photos and files (at most {MAX_FILE_MB} MB each)</span>
    <input
      type="file"
      multiple
      accept="image/*,application/pdf"
      disabled={busy}
      onchange={(e) => {
        files = [...files, ...[...(e.currentTarget.files ?? [])].map(pick)];
        e.currentTarget.value = '';
      }}
    />
  </label>
  {#if files.length > 0}
    <ul class="files wide" data-testid="picked">
      {#each files as p (p.key)}
        <li>
          <span>{p.file.name}{p.state === 'sending' ? ` ${p.percent}%` : ''}{p.error ? `: ${p.error}` : ''}{isHeic(p.file.name) ? ' (HEIC: kept, but it will not preview here)' : ''}</span>
          <button class="btn btn-quiet" type="button" aria-label="Remove {p.file.name}" disabled={busy} onclick={() => (files = files.filter((x) => x.key !== p.key))}>Remove</button>
        </li>
      {/each}
    </ul>
  {/if}

  <label class="field wide">
    <span>Name</span>
    <input type="text" maxlength="120" autocomplete="off" bind:this={nameBox} bind:value={draft.name} />
  </label>
  <label class="field">
    <span>Type</span>
    <select bind:value={draft.type}>
      <option value="">Choose…</option>
      {#each data.types as t (t)}<option value={t}>{assetWord(t)}</option>{/each}
    </select>
    {#if TYPE_HINTS[draft.type]}<small>{TYPE_HINTS[draft.type]}</small>{/if}
  </label>
  <label class="field">
    <span>Place</span>
    <select bind:value={draft.place}>
      <option value="">No place yet</option>
      {#each data.places as p (p.id)}<option value={p.id}>{placeName(data.places, p.id)}</option>{/each}
      <option value="new">New place…</option>
    </select>
  </label>
  {#if draft.place === 'new'}
    <label class="field wide">
      <span>Name of the new place</span>
      <input type="text" maxlength="80" autocomplete="off" bind:value={draft.newPlace} />
    </label>
  {/if}
  <label class="field"><span>Make</span><input type="text" maxlength="100" autocomplete="off" bind:value={draft.make} /></label>
  <label class="field"><span>Model</span><input type="text" maxlength="100" autocomplete="off" bind:value={draft.model} /></label>
  <label class="field"><span>Serial number</span><input type="text" maxlength="100" autocomplete="off" autocapitalize="off" bind:value={draft.serial} /></label>
  {#if asks('vin', draft.type)}
    <label class="field"><span>VIN</span><input type="text" maxlength="200" autocomplete="off" autocapitalize="characters" bind:value={draft.vin} /></label>
  {/if}
  {#if asks('plate', draft.type)}
    <label class="field"><span>Licence plate</span><input type="text" maxlength="20" autocomplete="off" autocapitalize="characters" bind:value={draft.plate} /></label>
  {/if}
  {#if asks('tire_size', draft.type)}
    <label class="field"><span>Tire size</span><input type="text" maxlength="40" autocomplete="off" bind:value={draft.tire_size} /></label>
  {/if}
  {#if asks('fuel', draft.type)}
    <label class="field"><span>Fuel</span><input type="text" maxlength="40" autocomplete="off" bind:value={draft.fuel} /></label>
  {/if}
  {#if asks('battery_profile', draft.type)}
    <label class="field"><span>Battery profile</span><input type="text" maxlength="200" autocomplete="off" bind:value={draft.battery_profile} /></label>
  {/if}
  <label class="field"><span>Bought on</span><input type="date" bind:value={draft.purchase_date} /></label>
  <label class="field"><span>Warranty ends</span><input type="date" bind:value={draft.warranty_end} /></label>
  <label class="field"><span>Price</span><input type="text" inputmode="decimal" autocomplete="off" bind:value={draft.price} /></label>
  <label class="field"><span>Currency</span><input type="text" maxlength="3" autocomplete="off" autocapitalize="characters" bind:value={draft.currency} /></label>
  <label class="field wide"><span>Tags, with commas between</span><input type="text" autocomplete="off" autocapitalize="off" bind:value={draft.tags} /></label>
  <label class="field wide"><span>Notes</span><textarea rows="3" bind:value={draft.notes}></textarea></label>

  {#if error}<p class="bad wide" role="alert">{error}</p>{/if}

  <div class="actions wide">
    <button class="btn btn-primary" type="submit" disabled={busy}>{busy ? 'Saving' : 'Save'}</button>
    <button class="btn" type="button" disabled={busy} onclick={() => void save(true)}>Save and add another</button>
    <button class="btn btn-quiet" type="button" disabled={busy} onclick={onclose}>Close</button>
  </div>
</form>

<style>
  .form {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(16rem, 100%), 1fr));
    gap: var(--sp-3);
    max-width: 70rem;
  }

  h2,
  .saved,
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

  .files {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .files li,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .files li {
    justify-content: space-between;
    overflow-wrap: anywhere;
  }

  .saved {
    padding: var(--sp-3);
    border-radius: var(--radius);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
  }

  .bad {
    color: var(--needs);
  }
</style>
