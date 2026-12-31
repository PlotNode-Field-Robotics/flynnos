// Open an item at the part a search found (FT-2011): `/i/FT-2#c12` is a
// comment, `/i/CDX-3#wiring` the section under that heading. The anchors are
// the server's (crates/flynnos-mcp/src/recall/text.rs).

/** The event a screen listens for to unfold what holds an anchor. */
export const REVEAL = 'flynn:reveal';

/** A heading's words as the server names its section. */
export function slugOf(text: string): string {
  const words = text.match(/[\p{L}\p{N}]+/gu) ?? [];
  return Array.from(words.map((w) => w.toLowerCase()).join('-') || 'section')
    .slice(0, 60)
    .join('');
}

/** The element an anchor names, or null while it is not on the page. */
export function findAnchor(root: ParentNode, anchor: string): Element | null {
  const comment = /^c(\d+)$/.exec(anchor);
  if (comment) return root.querySelector(`[data-comment="${comment[1]}"]`);
  const headings = new Map<string, Element>();
  const seen = new Map<string, number>();
  for (const h of root.querySelectorAll('h2, h3, h4')) {
    const base = slugOf(h.textContent ?? '');
    const n = (seen.get(base) ?? 0) + 1;
    seen.set(base, n);
    headings.set(n === 1 ? base : `${base}-${n}`, h);
  }
  // a long section is cut into parts, and a status update into its lines
  const name = anchor.replace(/-part\d+$/, '');
  return headings.get(name) ?? headings.get(name.replace(/-\d+$/, '')) ?? null;
}

/** An anchor that points somewhere lower than the top of the page. */
export function isPlace(anchor: string | undefined): anchor is string {
  return !!anchor && !['body', 'top', 'about', 'summary'].includes(anchor);
}

let timer: ReturnType<typeof setTimeout> | undefined;

/** Scroll to an anchor once the page has drawn it; give up after 5 seconds. */
export function reveal(anchor: string) {
  clearTimeout(timer);
  let tries = 50;
  const look = () => {
    // told on each try: the screen may not have been listening yet
    dispatchEvent(new CustomEvent(REVEAL, { detail: anchor }));
    const at = findAnchor(document, anchor);
    if (at) at.scrollIntoView({ block: 'start' });
    else if (--tries > 0) timer = setTimeout(look, 100);
  };
  timer = setTimeout(look, 0);
}
