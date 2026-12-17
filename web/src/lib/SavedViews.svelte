<script lang="ts">
  // Saved views: a name for the screen's current choices (kind, layout, sort,
  // filters, words, smart filter). Kept on this device only; the screen says so.
  import { listSaved, removeSaved, saveView, type SavedView } from './savedViews';

  interface Props {
    /** The address query of the screen as it is now. */
    query: string;
    /** Put a saved view's choices back. */
    onopen: (query: string) => void;
  }
  let { query, onopen }: Props = $props();

  let list = $state<SavedView[]>(listSaved());
  let naming = $state(false);
  let name = $state('');
  let failed = $state(false);

  function save() {
    const next = saveView(name, query);
    if (next) {
      list = next;
      naming = false;
      name = '';
      failed = false;
    } else {
      failed = true;
    }
  }
</script>

<div class="saved" role="group" aria-label="Saved views" data-saved>
  {#each list as v (v.id)}
    <span class="chip">
      <button class="btn name" type="button" onclick={() => onopen(v.query)}>{v.name}</button>
      <button class="btn x" type="button" aria-label={`Remove the saved view ${v.name}`} onclick={() => (list = removeSaved(v.id))}>×</button>
    </span>
  {/each}
  {#if naming}
    <form
      class="naming"
      onsubmit={(e) => {
        e.preventDefault();
        save();
      }}
    >
      <input type="text" aria-label="Name for this view" bind:value={name} maxlength="60" autocomplete="off" placeholder="Name this view" />
      <button class="btn btn-primary" type="submit">Save</button>
      <button class="btn" type="button" onclick={() => (naming = false)}>Cancel</button>
    </form>
  {:else}
    <button class="btn" type="button" onclick={() => (naming = true)}>Save this view</button>
  {/if}
  {#if failed}<span class="note" role="alert">Give it a name (and check this browser lets the page store things).</span>{/if}
  {#if list.length > 0 || naming}<span class="note">Saved on this device only.</span>{/if}
</div>

<style>
  .saved {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .chip {
    display: inline-flex;
    gap: 1px;
  }

  .x {
    min-width: 44px;
    padding: 0;
  }

  .naming {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  input {
    min-height: 44px;
    font-size: 16px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
  }

  .note {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }
</style>
