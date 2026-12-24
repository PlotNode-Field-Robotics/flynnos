<script lang="ts">
  // Detail as a sheet: a bottom sheet on a phone (drag the handle down to
  // dismiss), a side panel on a desktop. A native <dialog>, so focus is kept
  // inside, Escape closes it and the page behind is inert.
  import type { Snippet } from 'svelte';

  let {
    open,
    title,
    onclose,
    children,
  }: { open: boolean; title: string; onclose: () => void; children: Snippet } = $props();

  let dlg: HTMLDialogElement | undefined = $state();
  let startY: number | null = null;
  let dy = 0;

  $effect(() => {
    if (!dlg) return;
    if (open && !dlg.open) dlg.showModal();
    else if (!open && dlg.open) dlg.close();
  });

  function down(e: PointerEvent) {
    startY = e.clientY;
    dy = 0;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (startY === null || !dlg) return;
    dy = Math.max(0, e.clientY - startY);
    // CSSOM, not a style attribute: allowed under style-src 'self'
    dlg.style.transform = `translateY(${dy}px)`;
  }

  function up() {
    if (startY === null || !dlg) return;
    const far = dy > 80;
    startY = null;
    dlg.style.transform = '';
    if (far) onclose();
  }

  /** The dialog was closed. When that was Escape, the page is asked; if it keeps the sheet, the sheet comes back. */
  function closed() {
    if (!open) return;
    onclose();
    if (open && dlg && !dlg.open) dlg.showModal();
  }

  function backdrop(e: MouseEvent) {
    if (e.target === dlg) onclose();
  }
</script>

<!-- the dialog element handles Escape itself; the click is only the backdrop -->
<dialog bind:this={dlg} aria-label={title} onclose={closed} onclick={backdrop}>
  <div
    class="handle"
    role="presentation"
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onpointercancel={up}
  >
    <span></span>
  </div>
  <header>
    <h2>{title}</h2>
    <button class="btn btn-quiet" type="button" onclick={onclose}>Close</button>
  </header>
  <div class="body">{@render children()}</div>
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
    max-height: none;
    overflow: hidden;
    /* phone: bottom sheet */
    inset: auto 0 0 0;
    width: 100%;
    max-height: 82dvh;
    border-radius: var(--radius) var(--radius) 0 0;
    padding-bottom: var(--safe-b);
  }

  @supports (backdrop-filter: blur(1px)) {
    dialog {
      background: var(--glass-bg);
      backdrop-filter: var(--glass-blur);
    }
  }

  dialog[open] {
    display: flex;
    flex-direction: column;
    animation: rise var(--t-med) var(--ease);
  }

  dialog::backdrop {
    background: var(--scrim);
  }

  .handle {
    display: flex;
    justify-content: center;
    padding: var(--sp-3) 0 var(--sp-1);
    touch-action: none;
    cursor: grab;
  }

  .handle span {
    width: 40px;
    height: 4px;
    border-radius: 2px;
    background: var(--line-strong);
  }

  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 var(--sp-4);
  }

  .body {
    padding: var(--sp-3) var(--sp-4) var(--sp-5);
    overflow: auto;
  }

  @keyframes rise {
    from {
      transform: translateY(24px);
      opacity: 0;
    }
  }

  @media (min-width: 900px) {
    dialog {
      inset: var(--sp-4) var(--sp-4) var(--sp-4) auto;
      width: 420px;
      /* a long one scrolls inside; without this it runs off the screen */
      max-height: calc(100dvh - 2 * var(--sp-4));
      border-radius: var(--radius);
      padding-bottom: 0;
    }

    .handle {
      display: none;
    }

    header {
      padding-top: var(--sp-4);
    }
  }
</style>
