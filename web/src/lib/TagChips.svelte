<script lang="ts">
  // A ticket's tags as chips (FT-673): each tag a chip with ✕ that saves its
  // removal, and a box that adds a tag on Enter or a comma. The box suggests
  // tags already used on other items, read from the local index copy
  // (lib/localIndex.svelte.ts) through a native datalist, so the keyboard and
  // screen readers work as with any text box. No copy, no suggestions. The
  // page saves; this only says what the list should become.
  import { allItems } from './localIndex.svelte';
  import { MAX_TAGS, tagSlugs } from './tickets';

  let {
    tags,
    disabled = false,
    prov,
    onchange,
  }: {
    /** The tags as the server holds them. */
    tags: string[];
    disabled?: boolean;
    /** The provenance label of the field, kept on the wrapper for the page's marks. */
    prov?: string | null;
    /** The whole new list; called once per add or removal. */
    onchange: (next: string[]) => void;
  } = $props();

  let draft = $state('');
  const uid = $props.id();

  // the most used tags first, without the ones this ticket already has
  const suggestions = $derived.by((): string[] => {
    const count: Record<string, number> = {};
    for (const i of allItems()) for (const t of i.tags) count[t] = (count[t] ?? 0) + 1;
    return Object.entries(count)
      .filter(([t]) => !tags.includes(t))
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .slice(0, 200)
      .map(([t]) => t);
  });
  const full = $derived(tags.length >= MAX_TAGS);

  function add() {
    const fresh = tagSlugs(draft).filter((t) => !tags.includes(t));
    draft = '';
    if (fresh.length === 0) return;
    onchange([...tags, ...fresh].slice(0, MAX_TAGS));
  }

  function keys(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === ',') {
      e.preventDefault();
      add();
    }
  }

  /** A comma typed or pasted adds what is before it, as Enter does. */
  function typed() {
    if (draft.includes(',')) add();
  }
</script>

<div class="chips" data-field="tags" data-prov={prov ?? undefined} data-testid="tag-chips">
  <ul class="list" aria-label="Tags">
    {#each tags as t (t)}
      <!-- one line, so the chip's text is the tag alone -->
      <li class="tag"><span>{t}</span><button type="button" class="x" aria-label="Remove tag {t}" title="Remove {t}" {disabled} onclick={() => onchange(tags.filter((x) => x !== t))}></button></li>
    {/each}
  </ul>
  {#if !full}
    <label class="sr-only" for="{uid}-add">Add a tag</label>
    <input
      id="{uid}-add"
      class="add"
      type="text"
      list={suggestions.length ? `${uid}-tags` : undefined}
      bind:value={draft}
      placeholder="Add tag"
      autocomplete="off"
      autocapitalize="none"
      enterkeyhint="done"
      {disabled}
      onkeydown={keys}
      oninput={typed}
    />
    {#if suggestions.length}
      <datalist id="{uid}-tags">
        {#each suggestions as s (s)}<option value={s}></option>{/each}
      </datalist>
    {/if}
  {/if}
</div>

<style>
  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.3rem;
    min-width: 0;
  }
  .list {
    display: contents;
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .tag {
    display: inline-flex;
    align-items: center;
    gap: 0.15rem;
    padding: 0 0.15rem 0 0.45rem;
    border: 1px solid var(--line);
    border-radius: 5px;
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    line-height: 1.6;
    background: var(--ink-3);
  }
  .x {
    min-width: 1.4rem;
    min-height: 1.4rem;
    padding: 0;
    border: 0;
    border-radius: 999px;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: 0.7rem;
    line-height: 1;
    cursor: pointer;
  }
  /* drawn, not text: a chip's text is its tag alone */
  .x::before {
    content: '✕';
  }
  .x:hover,
  .x:focus-visible {
    color: var(--text);
    background: var(--line);
  }
  .x:disabled {
    cursor: default;
    opacity: 0.5;
  }
  .add {
    flex: 1 1 6rem;
    min-width: 6rem;
    max-width: 12rem;
    padding: 0.1rem 0.4rem;
    border: 1px dashed var(--line);
    border-radius: 5px;
    background: transparent;
    color: var(--text);
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
  }
  .add:focus {
    border-style: solid;
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }
  @media (pointer: coarse) {
    .x {
      min-width: 44px;
      min-height: 44px;
    }
    .add {
      min-height: 44px;
    }
  }
</style>
