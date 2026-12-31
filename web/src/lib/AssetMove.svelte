<script lang="ts">
  // Move an asset to a place, or to a new one (FT-2012). A move is a new
  // location reading, so where it was stays on record.
  import { allItems, localIndex, openIndex, syncIndex } from './localIndex.svelte';
  import type { ItemResponse } from './item';
  import { failText, saveOp } from './ticketEdit';
  import { applyOnce } from './bulk';

  let { item, ondone }: { item: ItemResponse; ondone: () => unknown } = $props();

  let place = $state('');
  let name = $state('');
  let busy = $state(false);
  let error = $state('');
  let done = $state('');

  // the places come from the copy on this device
  $effect(() => {
    void openIndex().then(() => syncIndex());
  });
  const places = $derived.by(() => {
    void localIndex.version;
    return allItems()
      .filter((i) => i.id.startsWith('PL-'))
      .sort((a, b) => a.title.localeCompare(b.title));
  });

  async function move(e: SubmitEvent) {
    e.preventDefault();
    if (busy || !place || (place === 'new' && !name.trim())) return;
    busy = true;
    error = done = '';
    const wanted = name.trim();
    // a place of that name is that place: a second one is never made
    const known = places.find((p) => (place === 'new' ? p.title.trim().toLowerCase() === wanted.toLowerCase() : p.id === place));
    const to = place === 'new' ? known?.id : place;
    try {
      if (!to) {
        await applyOnce(
          [
            { op: 'create', kind: 'place', as: '$place', fields: { name: wanted } },
            { op: 'locate', asset: item.id, place: '$place' },
          ],
          'moved on the asset page',
        );
      } else await saveOp({ op: 'locate', asset: item.id, place: to }, 'moved on the asset page');
      // empty the form at once: a second press must have nothing to send
      done = `Moved to ${known?.title || wanted || to}.`;
      place = name = '';
      void syncIndex();
      await ondone();
    } catch (err) {
      error = failText(err);
    } finally {
      busy = false;
    }
  }
</script>

<form class="move" aria-label="Move to" onsubmit={move}>
  <label>
    <span>Move to</span>
    <select bind:value={place}>
      <option value="">Choose a place…</option>
      {#each places as p (p.id)}<option value={p.id}>{p.title || p.id}</option>{/each}
      <option value="new">New place…</option>
    </select>
  </label>
  {#if place === 'new'}
    <label><span>Name of the new place</span><input type="text" maxlength="80" autocomplete="off" bind:value={name} /></label>
  {/if}
  <button class="btn btn-primary" type="submit" disabled={busy || !place || (place === 'new' && !name.trim())}>{busy ? 'Moving' : 'Move'}</button>
  {#if done}<p class="done" role="status">{done}</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
</form>

<style>
  .move {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--sp-2);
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

  p {
    color: var(--needs);
  }

  .done {
    color: var(--text-dim);
  }
</style>
