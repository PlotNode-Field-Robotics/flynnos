<script lang="ts">
  // The command palette: every declared action in one list you can filter.
  // It opens from the visible Commands button (touch) or from the shortcut
  // (desktop). A native <dialog>: focus stays inside, Escape closes it.
  import { actions, isEnabled, palette, shortcutLabel } from './actions.svelte';

  let dlg: HTMLDialogElement | undefined = $state();
  let input: HTMLInputElement | undefined = $state();
  let query = $state('');

  const rows = $derived(
    actions()
      .filter((a) => isEnabled(a) && a.label.toLowerCase().includes(query.trim().toLowerCase()))
      .sort((a, b) => a.label.localeCompare(b.label)),
  );

  $effect(() => {
    if (!dlg) return;
    if (palette.open && !dlg.open) {
      query = '';
      dlg.showModal();
      input?.focus();
    } else if (!palette.open && dlg.open) dlg.close();
  });

  function pick(run: () => void | Promise<void>) {
    palette.open = false;
    void run();
  }

  function backdrop(e: MouseEvent) {
    if (e.target === dlg) palette.open = false;
  }
</script>

<!-- the dialog handles Escape itself; the click is only the backdrop -->
<dialog
  bind:this={dlg}
  data-palette
  aria-label="Commands"
  onclose={() => {
    // a late close event of an earlier closing must not shut a palette that
    // has been opened again since
    if (dlg?.open) return;
    palette.open = false;
    // some browsers keep focus on the hidden field, which would swallow keys
    input?.blur();
  }}
  onclick={backdrop}
>
  <div class="head">
    <label class="field">
      <span class="sr-only">Find a command</span>
      <input
        bind:this={input}
        bind:value={query}
        type="search"
        placeholder="Find a command"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
      />
    </label>
    <button class="btn btn-quiet" type="button" onclick={() => (palette.open = false)}>Close</button>
  </div>
  <ul class="rows">
    {#each rows as a (a.id)}
      <li>
        <button type="button" data-palette-item={a.id} onclick={() => pick(a.run)}>
          <span>{a.label}</span>
          {#if a.shortcut}<kbd class="kbd">{shortcutLabel(a.shortcut)}</kbd>{/if}
        </button>
      </li>
    {:else}
      <li class="none">No command matches.</li>
    {/each}
  </ul>
</dialog>

<style>
  dialog {
    position: fixed;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line-strong);
    color: var(--text);
    background: var(--glass-solid);
    max-width: none;
    inset: var(--safe-t) 0 auto 0;
    width: 100%;
    max-height: 80dvh;
    border-radius: 0 0 var(--radius) var(--radius);
    overflow: hidden;
  }

  dialog[open] {
    display: flex;
    flex-direction: column;
  }

  dialog::backdrop {
    background: rgb(5 6 8 / 0.6);
  }

  .head {
    display: flex;
    gap: var(--sp-2);
    padding: var(--sp-3);
    border-bottom: 1px solid var(--line);
  }

  .field {
    flex: 1;
  }

  input {
    width: 100%;
    min-height: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-2);
    /* 16px so iOS does not zoom on focus */
    font-size: 16px;
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
  }

  li + li {
    border-top: 1px solid var(--line);
  }

  li button {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    width: 100%;
    min-height: 52px;
    padding: var(--sp-2) var(--sp-4);
    background: transparent;
    border: 0;
    text-align: left;
  }

  li button:hover,
  li button:focus-visible {
    background: var(--ink-3);
  }

  .none {
    padding: var(--sp-4);
    color: var(--text-dim);
  }

  @media (min-width: 900px) {
    dialog {
      inset: 12vh auto auto 50%;
      transform: translateX(-50%);
      width: min(560px, 92vw);
      border-radius: var(--radius);
    }
  }
</style>
