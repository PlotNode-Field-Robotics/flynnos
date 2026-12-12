<script lang="ts">
  // Add a ticket category (FT-685): type a name, see the code made from it, and
  // press Add. A new area is Flynn's alone, so it asks for a passkey check; a
  // sub-category does not. Used on the Categories page (where the place is
  // given) and inside the New ticket form (where it is picked). It is not a
  // <form>, because the New ticket form around it is one.
  import { categories, codeOf, codeTaken, isArea, loadCategories, noteAdded } from './categories.svelte';
  import { addCategory, sayCategory } from './categoryEdit';

  let {
    area,
    onadded,
    oncancel,
  }: {
    /** The area it goes under, '' for a new area; left out, the person picks. */
    area?: string;
    /** Added, and the list is read again. */
    onadded: (code: string, label: string) => void;
    oncancel: () => void;
  } = $props();

  const uid = $props.id();
  const MAX_NAME = 80;

  let picked = $state('');
  let name = $state('');
  let busy = $state(false);
  let error = $state('');
  let box = $state<HTMLInputElement>();

  const list = $derived(categories.list ?? []);
  const areas = $derived(list.filter((c) => isArea(c) && !c.hidden).sort((a, b) => a.label.localeCompare(b.label)));
  const under = $derived(area ?? picked);
  const part = $derived(codeOf(name));
  const code = $derived(part && under ? `${under}.${part}` : part);
  const taken = $derived(code ? codeTaken(code, list) : '');
  const ready = $derived(code !== '' && taken === '' && !busy);

  $effect(() => {
    box?.focus();
  });

  async function add() {
    if (!ready) return;
    busy = true;
    error = '';
    const made = { code, label: name.trim() };
    try {
      await addCategory(made.code, made.label);
      await loadCategories();
      // it is added even when the list could not be read again
      noteAdded(made.code, made.label);
      onadded(made.code, made.label);
    } catch (e) {
      // someone may have added it meanwhile, or it may be in after all: look again
      await loadCategories();
      error = sayCategory(e);
    } finally {
      busy = false;
    }
  }

  function keys(e: KeyboardEvent) {
    if (e.key === 'Enter' && e.target instanceof HTMLInputElement) {
      // Enter adds the category; it never sends the form around this
      e.preventDefault();
      void add();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!busy) oncancel();
    }
  }
</script>

<div class="add" role="group" aria-label="New category" data-add-category>
  {#if area === undefined}
    <label class="field">
      <span class="lbl">Where</span>
      <select bind:value={picked} disabled={busy} onkeydown={keys}>
        <option value="">A new area</option>
        {#each areas as a (a.code)}<option value={a.code}>Under {a.label}</option>{/each}
      </select>
    </label>
  {/if}
  <label class="field">
    <span class="lbl">{under === '' ? 'Area name' : 'Sub-category name'}</span>
    <input
      bind:this={box}
      type="text"
      bind:value={name}
      maxlength={MAX_NAME}
      disabled={busy}
      autocomplete="off"
      onkeydown={keys}
      autocapitalize="words"
      aria-describedby={`${uid}-code`}
    />
  </label>
  <p class="hint" class:bad={taken !== ''} id={`${uid}-code`} role="status" data-category-code>
    {#if code}Code: <code>{code}</code>{#if taken}. {taken}{/if}{:else if name.trim()}Use at least one letter (a to z) or digit.{:else}The code is made from the name.{/if}
  </p>
  {#if error}<p class="bad" role="alert">{error}</p>{/if}
  <div class="acts">
    <button class="btn" type="button" onclick={oncancel} disabled={busy}>Cancel</button>
    <button class="btn btn-primary" type="button" onclick={() => void add()} disabled={!ready}>
      {busy ? 'Adding' : under === '' ? 'Add with passkey' : 'Add'}
    </button>
  </div>
</div>

<style>
  .add {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    min-width: 0;
  }

  .lbl {
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  select,
  input {
    min-height: 44px;
    min-width: 0;
    padding: 0 var(--sp-3);
    font: inherit;
    font-size: 16px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--ink-3);
    color: var(--text);
  }

  .hint {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }

  .bad {
    margin: 0;
    color: var(--down);
  }

  .acts {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
</style>
