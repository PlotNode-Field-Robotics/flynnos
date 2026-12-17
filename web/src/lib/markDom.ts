// The browser side of marks (FT-716): a selection turned into places in the
// page text, and a mark found again on screen. Every piece of text the
// Markdown component draws with marks on is an element with `data-o`, its
// place in the page text (lib/markPlace.ts). Nothing here changes the page.

/** Letters of `el` before the point (node, offset). */
function lengthTo(el: Element, node: Node, offset: number): number {
  const r = document.createRange();
  r.setStart(el, 0);
  r.setEnd(node, offset);
  return r.toString().length;
}

/**
 * The places a selection covers in the page text: a point between pieces, or in
 * a code block, moves to the nearest piece. Null when the selection holds no text.
 */
export function selectionPlace(root: Element, range: Range): [number, number] | null {
  const leaves = root.querySelectorAll<HTMLElement>('[data-o]');
  const probe = document.createRange();
  const at = (el: HTMLElement, node: Node, offset: number) => {
    probe.selectNodeContents(el);
    return probe.comparePoint(node, offset);
  };
  let start = -1;
  for (const el of leaves) {
    const c = at(el, range.startContainer, range.startOffset);
    if (c > 0) continue;
    start = Number(el.dataset.o) + (c === 0 ? lengthTo(el, range.startContainer, range.startOffset) : 0);
    break;
  }
  let end = -1;
  for (let i = leaves.length - 1; i >= 0; i--) {
    const el = leaves[i]!;
    const c = at(el, range.endContainer, range.endOffset);
    if (c < 0) continue;
    end = Number(el.dataset.o) + (c === 0 ? lengthTo(el, range.endContainer, range.endOffset) : (el.textContent ?? '').length);
    break;
  }
  return start >= 0 && end > start ? [start, end] : null;
}

/** The elements that draw a mark (a note's number is not one). */
export function markEls(root: Element, id: string): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>('[data-m]')].filter((e) => e.dataset.m?.split(' ').includes(id));
}

/** Where a mark is on screen, or null when it is not drawn. */
export function markRect(root: Element, id: string): DOMRect | null {
  const els = markEls(root, id);
  if (els.length === 0) return null;
  const r = document.createRange();
  r.setStartBefore(els[0]!);
  r.setEndAfter(els[els.length - 1]!);
  return r.getBoundingClientRect();
}

let lit: HTMLElement[] = [];
let off: ReturnType<typeof setTimeout> | undefined;

/** Scrolls to a mark and lights it for a moment. */
export function flash(root: Element, id: string, reduce: boolean): boolean {
  const els = markEls(root, id);
  const num = root.querySelector<HTMLElement>(`[data-note="${CSS.escape(id)}"]`);
  const first = els[0] ?? num;
  if (!first) return false;
  first.scrollIntoView({ block: 'center', behavior: reduce ? 'auto' : 'smooth' });
  for (const e of lit) e.classList.remove('flash');
  lit = els.length > 0 ? els : [first];
  for (const e of lit) e.classList.add('flash');
  clearTimeout(off);
  off = setTimeout(() => {
    for (const e of lit) e.classList.remove('flash');
    lit = [];
  }, 1400);
  return true;
}

/** The id of the newest mark under a click, or null. */
export function markAt(target: EventTarget | null): string | null {
  const el = (target as Element | null)?.closest?.('[data-m]') as HTMLElement | null;
  return el?.dataset.m?.split(' ').at(-1) ?? null;
}
