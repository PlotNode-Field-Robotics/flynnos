<script lang="ts">
  // Find one item by words or id in the copy on this device and pick it: a
  // search box with the best matches under it, each a button. Enter picks the
  // best one. A ticket's Links tab (FT-690) and the New ticket form's Blocked
  // by (FT-691) use it.
  import KindIcon from './KindIcon.svelte';
  import StatusPill from './StatusPill.svelte';
  import { searchItems } from './find';
  import { localIndex, type IndexItem } from './localIndex.svelte';

  let {
    items,
    label,
    hideLabel = false,
    focus = false,
    disabled = false,
    none = 'Nothing on this device matches.',
    note,
    onpick,
  }: {
    /** What may be found. */
    items: IndexItem[];
    label: string;
    /** The label is only heard (the place it stands in has its own heading). */
    hideLabel?: boolean;
    /** Put the cursor in the box when it opens. */
    focus?: boolean;
    disabled?: boolean;
    /** What it says when nothing matches. */
    none?: string;
    /** A few words about a match ('' for none). */
    note?: (id: string) => string;
    onpick: (i: IndexItem) => void;
  } = $props();

  const HITS = 8;
  let words = $state('');
  let box = $state<HTMLInputElement>();
  const hits = $derived(searchItems(items, { scope: 'all', text: words.trim() }, HITS));

  $effect(() => {
    if (focus) box?.focus();
  });

  function pick(i: IndexItem) {
    words = '';
    // the match that was pressed is gone: the cursor goes back to the box
    box?.focus();
    onpick(i);
  }

  /** Enter takes the best match; it never sends the form the box sits in. */
  function keys(e: KeyboardEvent) {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault();
    if (hits[0]) pick(hits[0]);
  }
</script>

<label class="field">
  <span class={hideLabel ? 'sr-only' : 'lbl'}>{label}</span>
  <input bind:this={box} type="search" bind:value={words} placeholder="Find by words or id" autocomplete="off" autocapitalize="none" {disabled} onkeydown={keys} />
</label>
{#if hits.length}
  <ul class="hits" aria-label="Matches">
    {#each hits as h (h.id)}
      <li>
        <button type="button" {disabled} onclick={() => pick(h)}>
          <KindIcon kind={h.kind} size={14} />
          <span class="mono">{h.id}</span>
          <span class="lt" title={h.title}>{h.title || '(untitled)'}</span>
          {#if note?.(h.id)}<span class="hint">{note(h.id)}</span>{/if}
          <StatusPill kind={h.kind} status={h.status} />
        </button>
      </li>
    {/each}
  </ul>
{:else if words.trim()}
  <span class="hint" role="status">{localIndex.state === 'syncing' && localIndex.count === 0 ? 'Getting the list of items' : none}</span>
{/if}

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    min-width: 0;
  }

  .lbl,
  .hint {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  input {
    width: 100%;
    box-sizing: border-box;
    min-height: 44px;
    padding: 6px var(--sp-3);
    /* 16 px at least: a phone does not zoom into a field it can read */
    font-size: max(16px, 1em);
    color: inherit;
    background: var(--ink-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
  }

  .hits {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .hits button {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 100%;
    min-height: 44px;
    padding: 0 var(--sp-2);
    border: 0;
    border-top: 1px solid var(--line);
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .hits button:hover {
    background: var(--ink-3);
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    white-space: nowrap;
  }

  .lt {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
