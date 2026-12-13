<script lang="ts">
  // The words of a page that can be marked (FT-716): watches the selection
  // inside the text and shows the bar (lib/MarkBar.svelte), and the "Removed.
  // Undo" line. It does nothing for a selection anywhere else, and nothing at
  // all while the page has no text. A mark is made from the page's plain text
  // (lib/markPlace.ts), not from the screen, so what is stored is the words.
  import { onDestroy, onMount } from 'svelte';
  import MarkBar from './MarkBar.svelte';
  import { markAt, markRect, selectionPlace } from './markDom';
  import { anchorOf, MAX_QUOTE, trimmed, type Layout, type Style } from './markPlace';
  import { addMark, marks, placeAgain, removeMark, setStyle, undoRemove } from './marks.svelte';

  let {
    root,
    layout,
    target,
    placed,
    replacing,
    onnote,
    onreplaced,
  }: {
    /** The element that holds the drawn text. */
    root: HTMLElement | null;
    layout: Layout | null;
    target: string;
    /** Where each mark is, by id. */
    placed: Map<string, { start: number; end: number; style: Style; t: number }>;
    /** The mark whose words are being picked again. */
    replacing: string | null;
    /** Open the note of a mark (or of a new one) for writing. */
    onnote: (id: string) => void;
    /** The picking is over (done or cancelled). */
    onreplaced: () => void;
  } = $props();

  interface Sel {
    start: number;
    end: number;
    rect: DOMRect | null;
    /** The mark the bar is about, when the words are exactly one. */
    id: string | null;
    long: boolean;
  }

  let sel = $state<Sel | null>(null);
  let bar = $state<{ focus: () => void } | null>(null);
  let said = $state('');
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pressed = 0;
  let range: Range | null = null;

  const dock = () => matchMedia('(pointer: coarse)').matches || innerWidth < 700;
  let docked = $state(false);
  const barEl = () => document.querySelector('[data-testid="mark-bar"]');

  /** The bar is about a mark that was pressed, with no words selected. */
  const byPress = () => sel !== null && sel.id !== null && range === null;

  function hide() {
    sel = null;
    range = null;
    said = '';
  }

  /** The newest mark that sits on exactly these words. */
  function exact(start: number, end: number): string | null {
    let at: string | null = null;
    let t = -Infinity;
    for (const [id, p] of placed) {
      if (p.start === start && p.end === end && p.t >= t) {
        at = id;
        t = p.t;
      }
    }
    return at;
  }

  function look() {
    if (!root || !layout) return hide();
    const s = getSelection();
    if (!s || s.rangeCount === 0 || s.isCollapsed) {
      // a press on the bar may collapse it on some browsers: the bar stays
      if (Date.now() - pressed < 400 || barEl()?.contains(document.activeElement)) return;
      // a press on a mark opened the bar: Safari tells of the moved cursor only after the press, and that must not close it
      if (byPress()) return;
      return hide();
    }
    const r = s.getRangeAt(0);
    if (!root.contains(r.commonAncestorContainer)) {
      if (barEl()?.contains(document.activeElement)) return;
      return hide();
    }
    const at = selectionPlace(root, r);
    const t = at ? trimmed(layout, at[0], at[1]) : null;
    if (!t) return hide();
    range = r.cloneRange();
    docked = dock();
    const first = !sel;
    sel = { start: t[0], end: t[1], rect: r.getBoundingClientRect(), id: exact(t[0], t[1]), long: t[1] - t[0] > MAX_QUOTE };
    if (first) said = 'Mark bar open. Press Alt and M to move to it.';
  }

  /** The selection moved: look at it once it has settled (a drag on a touch screen sends many). */
  function changed() {
    clearTimeout(timer);
    timer = setTimeout(look, 120);
  }

  function reposition() {
    if (!sel || !range) return;
    sel = { ...sel, rect: range.getBoundingClientRect() };
  }

  let frame = 0;
  function scrolled() {
    if (!sel || frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      reposition();
    });
  }

  /** The bar had the keyboard: when it goes, the cursor goes back to where it came from (or the page text), not to nowhere. */
  function giveBack() {
    if (!barEl()?.contains(document.activeElement)) return;
    const back = comeFrom && comeFrom.isConnected && !barEl()?.contains(comeFrom) ? comeFrom : root;
    comeFrom = null;
    back?.focus({ preventScroll: true });
  }
  let comeFrom: HTMLElement | null = null;

  function clear() {
    giveBack();
    getSelection()?.removeAllRanges();
    hide();
  }

  /** A press on a mark with nothing selected offers what can be done with it. */
  function click(e: MouseEvent) {
    if (!root || !getSelection()?.isCollapsed) return;
    const note = (e.target as Element).closest?.('.nn') as HTMLElement | null;
    if (note?.dataset.note) {
      onnote(note.dataset.note);
      return;
    }
    if ((e.target as Element).closest?.('a')) return;
    const id = markAt(e.target);
    const p = id ? placed.get(id) : undefined;
    if (!id || !p) return;
    docked = dock();
    sel = { start: p.start, end: p.end, rect: markRect(root, id), id, long: false };
    range = null;
    said = 'Mark bar open. Press Alt and M to move to it.';
  }

  /** A press anywhere else closes a bar that a press on a mark opened. */
  function elsewhere(e: MouseEvent) {
    const t = e.target as Element | null;
    if (!byPress() || t?.closest?.('[data-testid="mark-bar"]')) return;
    if (root?.contains(t) && markAt(t)) return;
    hide();
  }

  function keydown(e: KeyboardEvent) {
    if (!sel && !replacing) return;
    if (e.altKey && e.code === 'KeyM') {
      e.preventDefault();
      const from = document.activeElement as HTMLElement | null;
      if (from && from !== document.body && !barEl()?.contains(from)) comeFrom = from;
      bar?.focus();
    } else if (e.key === 'Escape') {
      if (replacing) onreplaced();
      giveBack();
      hide();
    }
  }

  function pick(style: Style) {
    if (!sel || !layout) return;
    if (sel.id) setStyle(sel.id, style);
    else addMark(target, style, anchorOf(layout, sel.start, sel.end));
    said = 'Marked.';
    clear();
  }

  function note() {
    if (!sel || !layout) return;
    const id = sel.id ?? addMark(target, 'note', anchorOf(layout, sel.start, sel.end), '');
    clear();
    onnote(id);
  }

  function remove() {
    const byKeys = barEl()?.contains(document.activeElement) ?? false;
    if (sel?.id) removeMark(sel.id);
    clear();
    // the Undo line is the next thing a keyboard needs
    if (byKeys) wantUndo = true;
  }
  let wantUndo = false;

  function replace() {
    if (!sel || !layout || !replacing) return;
    placeAgain(replacing, anchorOf(layout, sel.start, sel.end));
    clear();
    onreplaced();
  }

  function close() {
    if (replacing) onreplaced();
    clear();
  }

  onMount(() => {
    const down = (e: Event) => {
      if ((e.target as Element | null)?.closest?.('[data-testid="mark-bar"]')) pressed = Date.now();
    };
    document.addEventListener('selectionchange', changed);
    document.addEventListener('keydown', keydown);
    document.addEventListener('pointerdown', down, true);
    document.addEventListener('click', elsewhere);
    addEventListener('resize', reposition);
    addEventListener('scroll', scrolled, true);
    // words may already be selected when the layer arrives (the marks answered after the selection was made)
    changed();
    return () => {
      document.removeEventListener('selectionchange', changed);
      document.removeEventListener('keydown', keydown);
      document.removeEventListener('pointerdown', down, true);
      document.removeEventListener('click', elsewhere);
      removeEventListener('resize', reposition);
      removeEventListener('scroll', scrolled, true);
    };
  });
  onDestroy(() => {
    clearTimeout(timer);
    cancelAnimationFrame(frame);
  });

  $effect(() => {
    root?.addEventListener('click', click);
    return () => root?.removeEventListener('click', click);
  });

  // a page that was left or changed: the bar goes
  $effect(() => {
    void target;
    void layout;
    hide();
  });

  // the line of Remove stays for a moment, and while it has the cursor or the pointer; then Undo is gone
  let holding = $state(false);
  let undoEl = $state<HTMLElement | null>(null);
  $effect(() => {
    const u = marks.undo;
    if (!u) {
      holding = false;
      return;
    }
    if (holding) return;
    const t = setTimeout(
      () => {
        if (marks.undo === u) marks.undo = null;
      },
      Math.max(500, u.until - Date.now()),
    );
    return () => clearTimeout(t);
  });
  $effect(() => {
    if (undoEl && wantUndo) {
      wantUndo = false;
      undoEl.querySelector('button')?.focus();
    }
  });
  function toastKey(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    marks.undo = null;
    holding = false;
    root?.focus({ preventScroll: true });
  }

  const mode = $derived(replacing ? 'replace' : sel?.long ? 'long' : sel?.id ? 'existing' : 'new');
  const show = $derived(replacing !== null || sel !== null);
</script>

{#if show}
  <MarkBar
    bind:this={bar}
    {mode}
    rect={sel?.rect ?? null}
    dock={docked || !sel}
    style={sel?.id ? (placed.get(sel.id)?.style ?? null) : null}
    canPlace={sel !== null && !sel.long}
    onpick={pick}
    onnote={note}
    onremove={remove}
    onplace={replace}
    onclose={close}
  />
{/if}
<p class="sr" role="status">{said}</p>
{#if marks.undo}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div
    class="toast"
    role="status"
    data-testid="mark-undo"
    bind:this={undoEl}
    onfocusin={() => (holding = true)}
    onfocusout={() => (holding = false)}
    onmouseenter={() => (holding = true)}
    onmouseleave={() => (holding = false)}
    onkeydown={toastKey}
  >
    <span>Removed.</span>
    <button
      type="button"
      onclick={() => {
        undoRemove();
        root?.focus({ preventScroll: true });
      }}>Undo</button>
  </div>
{/if}

<style>
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: 0;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .toast {
    position: fixed;
    z-index: 55;
    bottom: calc(16px + var(--safe-b));
    left: 50%;
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 0 var(--sp-2) 0 var(--sp-4);
    border: 1px solid var(--line-strong);
    border-radius: 12px;
    background: var(--ink-2);
    box-shadow: 0 10px 30px rgb(0 0 0 / 0.55);
    transform: translateX(-50%);
  }

  .toast button {
    min-width: 44px;
    min-height: 44px;
    border: 0;
    background: none;
    color: var(--live);
    font: inherit;
    font-weight: 600;
  }
</style>
