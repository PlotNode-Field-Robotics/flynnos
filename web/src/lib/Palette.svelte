<script lang="ts">
  // The command palette and Find in one box: the shortcut opens it (Cmd K or
  // Ctrl K, a desktop extra). Its Commands button is hidden for now (FT-541
  // audit; TopBar.svelte keeps it behind a switch). Typing searches the index kept on
  // this device and lists matching commands; see FindPanel. A native <dialog>:
  // focus stays inside, Escape closes it.
  import { palette } from './actions.svelte';
  import FindPanel from './FindPanel.svelte';

  let dlg: HTMLDialogElement | undefined = $state();
  let panel: FindPanel | undefined = $state();

  $effect(() => {
    if (!dlg) return;
    if (palette.open && !dlg.open) {
      dlg.showModal();
      panel?.focus(true);
    } else if (!palette.open && dlg.open) dlg.close();
  });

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
    (document.activeElement as HTMLElement | null)?.blur();
  }}
  onclick={backdrop}
>
  <div class="head">
    <div class="panel">
      <FindPanel bind:this={panel} commands onrun={() => (palette.open = false)} />
    </div>
    <button class="btn btn-quiet" type="button" onclick={() => (palette.open = false)}>Close</button>
  </div>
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
    background: var(--scrim);
  }

  .head {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-2);
    padding: var(--sp-3);
    min-height: 0;
    max-height: 80dvh;
  }

  .panel {
    flex: 1;
    min-width: 0;
    display: flex;
    max-height: calc(80dvh - var(--sp-3) * 2);
  }

  .panel :global(.find) {
    flex: 1;
  }

  .head .btn {
    min-height: 44px;
  }

  @media (min-width: 900px) {
    dialog {
      inset: 12vh auto auto 50%;
      transform: translateX(-50%);
      width: min(620px, 92vw);
      border-radius: var(--radius);
    }
  }
</style>
