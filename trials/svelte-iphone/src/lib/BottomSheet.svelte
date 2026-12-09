<script lang="ts">
  import type { Snippet } from "svelte";
  import { Dialog } from "bits-ui";

  type Props = {
    open: boolean;
    title: string;
    onopenchange?: (open: boolean) => void;
    children: Snippet;
  };
  let { open, title, onopenchange, children }: Props = $props();

  // Drag-to-dismiss on pointer events. The Dialog gives focus trap, Escape, scroll lock
  // and screen-reader semantics; the handle only moves the panel. A Close button is the
  // non-gesture way out.
  const DISMISS_DISTANCE = 120; // px
  const DISMISS_VELOCITY = 0.6; // px per ms

  let dragY = $state(0);
  let dragging = $state(false);
  let startY = 0;
  let lastY = 0;
  let lastT = 0;
  let velocity = 0;

  function setOpen(next: boolean) {
    if (!next) {
      dragY = 0;
      dragging = false;
    }
    onopenchange?.(next);
  }

  function down(e: PointerEvent) {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragging = true;
    startY = lastY = e.clientY;
    lastT = e.timeStamp;
    velocity = 0;
  }

  function move(e: PointerEvent) {
    if (!dragging) return;
    dragY = Math.max(0, e.clientY - startY);
    const dt = e.timeStamp - lastT;
    if (dt > 0) velocity = (e.clientY - lastY) / dt;
    lastY = e.clientY;
    lastT = e.timeStamp;
  }

  function up() {
    if (!dragging) return;
    dragging = false;
    if (dragY > DISMISS_DISTANCE || velocity > DISMISS_VELOCITY) setOpen(false);
    else dragY = 0;
  }
</script>

<Dialog.Root {open} onOpenChange={setOpen}>
  <Dialog.Portal>
    <Dialog.Overlay class="sheet-overlay" />
    <Dialog.Content class="sheet-wrap" data-testid="sheet">
      <div class="sheet" class:dragging style:transform={dragY ? `translateY(${dragY}px)` : null}>
        <div
          class="grab"
          role="presentation"
          data-testid="sheet-handle"
          onpointerdown={down}
          onpointermove={move}
          onpointerup={up}
          onpointercancel={up}
        >
          <span class="bar"></span>
        </div>
        <div class="head">
          <Dialog.Title class="sheet-title">{title}</Dialog.Title>
          <Dialog.Close class="sheet-close">Close</Dialog.Close>
        </div>
        <div class="body">
          {@render children()}
        </div>
      </div>
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

<style>
  :global(.sheet-overlay) {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.5);
    z-index: 50;
  }
  :global(.sheet-wrap) {
    position: fixed;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 51;
    max-width: 640px;
    margin: 0 auto;
    outline: none;
  }
  .sheet {
    background: var(--panel);
    border: 1px solid var(--line);
    border-bottom: 0;
    border-radius: 20px 20px 0 0;
    max-height: 80dvh;
    display: grid;
    grid-template-rows: auto auto 1fr;
    padding-bottom: var(--safe-b);
    transition: transform 0.2s ease-out;
  }
  .sheet.dragging {
    transition: none;
  }
  .grab {
    display: grid;
    place-items: center;
    height: 44px; /* touch target */
    touch-action: none; /* the handle owns the gesture; the body still scrolls */
    cursor: grab;
  }
  .bar {
    width: 44px;
    height: 5px;
    border-radius: 3px;
    background: var(--line);
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 16px 8px;
  }
  :global(.sheet-title) {
    font-size: 1.1rem;
    font-weight: 700;
  }
  .body {
    overflow: auto;
    padding: 0 16px 16px;
    overscroll-behavior: contain;
  }
</style>
