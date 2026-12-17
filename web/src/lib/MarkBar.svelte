<script lang="ts">
  // The bar that appears over selected words (FT-716): three colours, bold,
  // underline and a note. Over a mark that is there already it also removes.
  // On a computer it floats above the words (below them when there is no
  // room); on a touch screen or a narrow one it is docked at the bottom, clear
  // of the iPhone's home bar. The buttons take no focus from a mouse press, so
  // the selection stays; from the keyboard they are reached with Alt+M.
  import Icon from './Icon.svelte';
  import type { Style } from './markPlace';

  type Props = {
    mode: 'new' | 'existing' | 'replace' | 'long';
    rect: DOMRect | null;
    dock: boolean;
    /** The style of the mark the bar is for. */
    style?: Style | null;
    /** Place again: there are words selected to place it on. */
    canPlace?: boolean;
    onpick: (s: Style) => void;
    onnote: () => void;
    onremove: () => void;
    onplace: () => void;
    onclose: () => void;
  };
  let { mode, rect, dock, style = null, canPlace = false, onpick, onnote, onremove, onplace, onclose }: Props = $props();

  let el = $state<HTMLDivElement | null>(null);

  const COLOURS: { s: Style; label: string }[] = [
    { s: 'yellow', label: 'Yellow highlight' },
    { s: 'green', label: 'Green highlight' },
    { s: 'blue', label: 'Blue highlight' },
  ];

  /** Put the cursor on the first button (the keyboard way in). */
  export function focus() {
    el?.querySelector<HTMLElement>('button:not(:disabled)')?.focus();
  }

  /** Above the words, or below when the top bar is in the way; inside the window either way. */
  $effect(() => {
    if (!el || dock || !rect) return;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const top = rect.top - h - 10 < 64 ? rect.bottom + 10 : rect.top - h - 10;
    el.style.top = `${Math.max(8, Math.min(top, innerHeight - h - 8))}px`;
    el.style.left = `${Math.max(8, Math.min(rect.left + rect.width / 2 - w / 2, innerWidth - w - 8))}px`;
  });

  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onclose();
      return;
    }
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    const all = [...(el?.querySelectorAll<HTMLElement>('button:not(:disabled)') ?? [])];
    const at = all.indexOf(document.activeElement as HTMLElement);
    if (at < 0) return;
    e.preventDefault();
    all[(at + (e.key === 'ArrowRight' ? 1 : all.length - 1)) % all.length]?.focus();
  }

  /** A press on the bar must not take the selection away. */
  const keep = (e: Event) => e.preventDefault();
</script>

<div
  bind:this={el}
  class="mbar"
  class:dock
  role="toolbar"
  aria-label={mode === 'replace' ? 'Place the note again' : 'Mark the selected words'}
  tabindex="-1"
  data-testid="mark-bar"
  onkeydown={keys}
  onmousedown={keep}
  onpointerdown={keep}
>
  {#if mode === 'long'}
    <span class="say">Pick a shorter piece: up to 1000 letters.</span>
  {:else if mode === 'replace'}
    <span class="say">{canPlace ? 'Place it on these words?' : 'Select the new words.'}</span>
    <button type="button" class="go" disabled={!canPlace} onclick={onplace}>Place here</button>
    <button type="button" class="plain" onclick={onclose}>Cancel</button>
  {:else}
    {#each COLOURS as c (c.s)}
      <button type="button" aria-label={c.label} aria-pressed={mode === 'existing' ? style === c.s : undefined} onclick={() => onpick(c.s)}>
        <i class={c.s}></i>
      </button>
    {/each}
    <hr />
    <button type="button" class="b" aria-label="Bold" aria-pressed={mode === 'existing' ? style === 'bold' : undefined} onclick={() => onpick('bold')}>B</button>
    <button type="button" class="u" aria-label="Underline" aria-pressed={mode === 'existing' ? style === 'underline' : undefined} onclick={() => onpick('underline')}>U</button>
    <hr />
    <button type="button" aria-label={mode === 'existing' ? 'Edit note' : 'Add a note'} onclick={onnote}><Icon name="note" /></button>
    {#if mode === 'existing'}
      <hr />
      <button type="button" aria-label="Remove mark" onclick={onremove}><Icon name="trash" /></button>
    {/if}
  {/if}
</div>

<style>
  .mbar {
    position: fixed;
    z-index: 50;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 4px;
    border: 1px solid var(--line-strong);
    border-radius: 12px;
    background: var(--ink-2);
    box-shadow: 0 10px 30px rgb(0 0 0 / 0.55);
    outline: none;
  }

  /* on a touch screen: along the bottom, above the home bar */
  .dock {
    top: auto;
    right: 12px;
    bottom: calc(12px + var(--safe-b));
    left: 12px;
    justify-content: space-between;
    padding: 6px 8px;
  }

  button {
    display: grid;
    place-items: center;
    min-width: 40px;
    height: 40px;
    padding: 0 var(--sp-1);
    border: 0;
    border-radius: 8px;
    background: none;
    color: var(--text);
    font-size: 15px;
  }

  .dock button {
    min-width: 44px;
    height: 44px;
  }

  button:hover:not(:disabled) {
    background: var(--ink-3);
  }

  button:focus-visible {
    outline: 2px solid var(--live);
    outline-offset: -2px;
  }

  button[aria-pressed='true'] {
    background: var(--live-soft);
    box-shadow: inset 0 0 0 1px var(--live);
  }

  button:disabled {
    opacity: 0.45;
  }

  i {
    display: block;
    width: 20px;
    height: 20px;
    border-radius: 50%;
  }

  i.yellow {
    background: #ffd646;
  }

  i.green {
    background: #3ddc97;
  }

  i.blue {
    background: #569cff;
  }

  .b {
    font-weight: 800;
  }

  .u {
    text-decoration: underline;
  }

  hr {
    width: 1px;
    height: 22px;
    margin: 0 4px;
    border: 0;
    background: var(--line-strong);
  }

  .say {
    padding: 0 var(--sp-3);
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .go {
    padding: 0 var(--sp-3);
    background: var(--live);
    color: var(--on-live);
    font-weight: 600;
  }

  .go:hover:not(:disabled) {
    background: var(--live-hover);
  }

  .plain {
    padding: 0 var(--sp-3);
    color: var(--text-dim);
  }
</style>
