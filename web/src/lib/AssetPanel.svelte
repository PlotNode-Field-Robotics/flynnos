<script lang="ts">
  // What an asset's page has besides its fields and links (FT-2012): where it
  // is, its meters and devices, a form for every field, and a button that adds
  // photos (on a phone it offers the camera).
  import { tick } from 'svelte';
  import AssetMeters from './AssetMeters.svelte';
  import AssetMove from './AssetMove.svelte';
  import AssetSecrets from './AssetSecrets.svelte';
  import { assetWord, TYPE_HINTS, asks, amountOf } from './assets';
  import { assetUpdate, dropped, formOf, rebase, type AssetForm } from './assetEdit';
  import { blobHref, type ItemAttachment, type ItemResponse } from './item';
  import type { FieldDef } from './registry';
  import { guardLeave, itemHref, openItem } from './router.svelte';
  import { failText, isConflict, saveOp } from './ticketEdit';
  import { addAll, MAX_FILE_MB, pick, type Picked } from './upload';

  let { item, defs, onchanged }: { item: ItemResponse; defs: readonly FieldDef[]; onchanged: () => unknown } = $props();

  let form = $state<AssetForm | null>(null);
  /** The item as the open form started from it: what a change is measured against. */
  let opened = $state.raw<{ v: string; form: AssetForm } | null>(null);
  let busy = $state(false);
  let note = $state<{ bad: boolean; text: string } | null>(null);
  /** A box that stops the save, and why, said beside it. */
  let wrong = $state<{ field: 'name' | 'price' | 'currency'; text: string } | null>(null);
  let files = $state<Picked[]>([]);
  let said = $state<HTMLElement>();
  let formEl = $state<HTMLFormElement>();

  const view = $derived(item.asset!);
  const attached = $derived(item.attachments ?? []);
  const pending = $derived(files.filter((p) => p.state !== 'done'));
  const added = $derived(files.length - pending.length);
  const dirty = $derived(!!form && !!opened && JSON.stringify(form) !== JSON.stringify(opened.form));
  const sending = $derived(files.some((p) => p.state === 'waiting' || p.state === 'sending'));
  const removes = $derived(form && opened ? dropped(opened.form, form) : []);
  const options = (name: string): string[] => defs.find((d) => d.name === name)?.options ?? [];
  const isHeic = (name: string, mime = ''): boolean => /\.hei[cf]$/i.test(name) || /hei[cf]/i.test(mime);
  const HEIC = 'This is a HEIC photo. It is kept, but it cannot be previewed here, only downloaded.';

  // typed text or a file on its way: leaving asks first
  $effect(() => {
    if (!dirty && !sending) return;
    const onLeave = (e: BeforeUnloadEvent) => e.preventDefault();
    addEventListener('beforeunload', onLeave);
    const unguard = guardLeave(() => confirm('Leave this page? What you have not saved is lost.'));
    return () => {
      removeEventListener('beforeunload', onLeave);
      unguard();
    };
  });

  /**
   * Show a message and bring it on screen (a phone's form is longer than the
   * screen). Centred: the page's comment box sticks over the bottom edge.
   */
  async function say(bad: boolean, text: string) {
    note = { bad, text };
    await tick();
    said?.scrollIntoView({ block: 'center' });
  }

  async function refuse(field: 'name' | 'price' | 'currency', text: string) {
    wrong = { field, text };
    note = null;
    await tick();
    formEl?.querySelector<HTMLElement>(`[name="${field}"]`)?.focus();
  }

  function edit() {
    opened = { v: item.v, form: formOf(item) };
    form = { ...opened.form };
    note = null;
    wrong = null;
  }

  /** Move the open form onto the item as it is now; returns what both sides changed. */
  function catchUp(): string[] {
    if (!form || !opened) return [];
    const now = formOf(item);
    const merged = rebase(form, opened.form, now);
    form = merged.form;
    opened = { v: item.v, form: now };
    return merged.both;
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!form || !opened || busy) return;
    wrong = null;
    if (!form.name.trim()) return refuse('name', 'Give it a name.');
    // a new currency alone rewrites the price too, so it is judged the same way
    const repriced = form.price !== opened.form.price || form.currency.trim().toUpperCase() !== opened.form.currency;
    if (form.price.trim() && repriced) {
      if (!/^[A-Za-z]{3}$/.test(form.currency.trim())) return refuse('currency', 'A currency is three letters, like USD.');
      if (!amountOf(form.price, form.currency)) return refuse('price', 'The price is not an amount like 100 or 99.95.');
    }
    const op = assetUpdate(item.id, opened.v, opened.form, form);
    if (!op) return void (form = null);
    busy = true;
    note = null;
    try {
      await saveOp(op, 'edited on the asset page');
      form = null;
      await onchanged();
      await say(false, 'Saved.');
    } catch (err) {
      if (isConflict(err)) {
        await onchanged();
        const both = catchUp();
        await say(
          true,
          both.length > 0
            ? `This changed since you opened it, so nothing was saved. Changed both there and by you: ${both.join(', ')}. Saving again keeps yours.`
            : 'This changed since you opened it, so nothing was saved. The newer values are in the form; yours are kept. Save again.',
        );
      } else await say(true, failText(err));
    } finally {
      busy = false;
    }
  }

  /** catchUp after something of our own: say so if it ran into typed text. */
  async function keepUp(): Promise<boolean> {
    const both = catchUp();
    if (both.length === 0) return false;
    await say(true, `Changed both elsewhere and by you: ${both.join(', ')}. Saving keeps yours.`);
    return true;
  }

  /** After a move or a reading: read the item again and move an open form onto it. */
  async function changed() {
    await onchanged();
    await keepUp();
  }

  async function run() {
    busy = true;
    await addAll(item.id, files, 'on the asset page');
    await onchanged();
    // an added file makes a newer copy: an open form moves onto it
    await keepUp();
    busy = false;
  }

  function add(picked: File[]) {
    if (busy || picked.length === 0) return;
    files = [...pending, ...picked.map(pick)];
    void run();
  }

  function retry(p: Picked) {
    if (busy) return;
    p.state = 'waiting';
    p.error = '';
    void run();
  }

  async function remove(a: ItemAttachment) {
    if (busy || !confirm(`Remove ${a.filename} from ${item.id}?`)) return;
    busy = true;
    try {
      await saveOp({ op: 'detach', link: a.link }, 'removed a file on the asset page');
      await onchanged();
      if (!(await keepUp())) await say(false, `${a.filename} removed.`);
    } catch (err) {
      await say(true, failText(err));
    } finally {
      busy = false;
    }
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


  {#each pending as p (p.key)}
    <div class="row" role="status">
      <span class:bad={p.state === 'failed'}>{p.file.name}: {p.state === 'failed' ? p.error : `${p.percent}%`}</span>
      {#if isHeic(p.file.name, p.file.type)}<span class="hint">{HEIC}</span>{/if}
      {#if p.state === 'failed'}
        {#if !p.hopeless}<button class="btn" type="button" disabled={busy} onclick={() => retry(p)}>Retry</button>{/if}
        <button class="btn btn-quiet" type="button" onclick={() => (files = files.filter((f) => f.key !== p.key))}>Dismiss</button>
      {/if}
    </div>
  {/each}
  {#if added > 0 && !sending}<p role="status">{added === 1 ? '1 file added.' : `${added} files added.`}</p>{/if}

  {#if attached.length > 0}
    <ul class="files" aria-label="Photos and files">
      {#each attached as a (a.link)}
        <li class="row">
          {#if a.forgotten}<span>{a.filename} (forgotten)</span>{:else}<a href={blobHref(a.hash)} target="_blank" rel="noopener">{a.filename}</a>{/if}
          {#if !a.forgotten && isHeic(a.filename, a.mime)}<span class="hint">{HEIC}</span>{/if}
          <button class="btn btn-quiet" type="button" disabled={busy} aria-label={`Remove ${a.filename}`} onclick={() => remove(a)}>Remove</button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if note && !form}<p bind:this={said} class:bad={note.bad} role={note.bad ? 'alert' : 'status'}>{note.text}</p>{/if}

  <dl class="facts">
    <dt>Where</dt>
    <dd data-testid="asset-where">
      {#if view.location?.place}
        <a href={itemHref(view.location.place.id)} onclick={(e) => openItem(e, view.location!.place!.id)}>{view.location.place.title ?? view.location.place.id}</a>
      {:else}
        No place yet
      {/if}
    </dd>
    {#if view.devices.length > 0}
      <dt>Device</dt>
      <dd>
        {#each view.devices as d, i (d.id)}{#if i}, {/if}<a href={itemHref(d.id)} onclick={(e) => openItem(e, d.id)}>{d.title ?? d.id}</a>{/each}
      </dd>
    {/if}
  </dl>

  {#if view.confirmed}
    <p data-testid="asset-confirmed-by">
      {view.confirmed.you ? 'Confirmed by you.' : `Confirmed by an agent (${view.confirmed.agent}), not by you.`}
    </p>
  {/if}

  <AssetMove {item} ondone={changed} />
  <AssetMeters {item} ondone={changed} />
  <AssetSecrets {item} onwrong={() => !form && edit()} onconfirmed={async () => {
    await onchanged();
    await keepUp();
  }} />

  {#if form}
    <form bind:this={formEl} class="form" aria-label="Edit asset" onsubmit={save}>
      <label class="field wide">
        <span>Name</span>
        <input type="text" name="name" maxlength="120" autocomplete="off" aria-invalid={wrong?.field === 'name'} bind:value={form.name} />
        {#if wrong?.field === 'name'}<small class="bad" role="alert">{wrong.text}</small>{/if}
      </label>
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
      {#if asks('vin', form.type)}
        <label class="field">
          <span>New VIN</span>
          <input type="text" maxlength="200" autocomplete="off" autocapitalize="characters" bind:value={form.vin} />
          <small>A stored one is kept hidden. Leave empty to keep it.</small>
        </label>
      {/if}
      {#if asks('tire_size', form.type)}<label class="field"><span>Tire size</span><input type="text" maxlength="40" autocomplete="off" bind:value={form.tire_size} /></label>{/if}
      {#if asks('fuel', form.type)}<label class="field"><span>Fuel</span><input type="text" maxlength="40" autocomplete="off" bind:value={form.fuel} /></label>{/if}
      {#if asks('battery_profile', form.type)}<label class="field"><span>Battery profile</span><input type="text" maxlength="200" autocomplete="off" bind:value={form.battery_profile} /></label>{/if}
      <label class="field"><span>Bought on</span><input type="date" bind:value={form.purchase_date} /></label>
      <label class="field"><span>Warranty ends</span><input type="date" bind:value={form.warranty_end} /></label>
      <label class="field">
        <span>Price</span>
        <input type="text" name="price" inputmode="decimal" autocomplete="off" aria-invalid={wrong?.field === 'price'} bind:value={form.price} />
        {#if wrong?.field === 'price'}<small class="bad" role="alert">{wrong.text}</small>{/if}
      </label>
      <label class="field">
        <span>Currency</span>
        <input type="text" name="currency" maxlength="3" autocomplete="off" autocapitalize="characters" aria-invalid={wrong?.field === 'currency'} bind:value={form.currency} />
        {#if wrong?.field === 'currency'}<small class="bad" role="alert">{wrong.text}</small>{/if}
      </label>
      <label class="field wide"><span>Tags, with commas between</span><input type="text" autocomplete="off" autocapitalize="off" bind:value={form.tags} /></label>
      <label class="field wide"><span>Notes</span><textarea rows="4" bind:value={form.notes}></textarea></label>
      {#if removes.length > 0}<p class="bad wide">Saving this type removes {removes.join(' and ')}: the new type cannot have it.</p>{/if}
      {#if note}<p bind:this={said} class="wide" class:bad={note.bad} role={note.bad ? 'alert' : 'status'}>{note.text}</p>{/if}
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

  .acts label:focus-within {
    outline: 2px solid var(--live);
    outline-offset: 2px;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    overflow-wrap: anywhere;
  }

  .files {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    margin: 0;
    padding: 0;
    list-style: none;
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
