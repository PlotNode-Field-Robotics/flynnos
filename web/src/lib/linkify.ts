// Record ids (tickets, decisions, Codex pages and the rest) and web addresses inside plain text (FT-1677).
// The text stays text: it is only cut into pieces, and a piece that is one of
// these carries where it goes. Nothing is read as markup.

import { goesWhereItReads, HIDDEN, safeHref } from './markdown';

export interface LinkPart {
  text: string;
  /** The record this piece names (`FT-12`, `F-058`, `D-90`). */
  id?: string;
  /** The web address this piece is. */
  href?: string;
}

// an address first, so an id inside one stays part of it (an over-long one is
// taken whole and left as text, never linked cut short: safeHref)
const FIND = /(https?:\/\/[^\s<>"'`]+)|(?<![\w-])((?:FT|CDX|PRC|AS|DV|RL|SU|NT|OL|CP|PJ|PE|PL|IN|SV|ST|SP|RD|CT|VT|F|D)-[0-9]{1,12})(?![\w-])/gi;

const OPENER: Record<string, string> = { ')': '(', ']': '[', '}': '{' };

/** An address without the punctuation of the sentence around it. One pass: the text may be hostile. */
function trimUrl(url: string): string {
  const count: Record<string, number> = { '(': 0, ')': 0, '[': 0, ']': 0, '{': 0, '}': 0 };
  for (const c of url) if (c in count) count[c]!++;
  let end = url.length;
  for (; end > 0; end--) {
    const last = url[end - 1]!;
    const open = OPENER[last];
    if (open !== undefined && count[open]! < count[last]!) count[last]!--;
    else if (!'.,;:!?*'.includes(last)) break;
  }
  return url.slice(0, end);
}

export function linkParts(src: string): LinkPart[] {
  const out: LinkPart[] = [];
  let last = 0;
  for (const m of src.matchAll(FIND)) {
    let part: LinkPart;
    if (m[1] !== undefined) {
      // the address part of a link form the Markdown reader did not take (`[a [b]](…)`) stays text
      if (src.slice(m.index - 2, m.index) === '](') continue;
      // some hidden characters count as spaces and end the match: look just past it too
      const after = String.fromCodePoint(src.codePointAt(m.index + m[1].length) ?? 32);
      const text = trimUrl(m[1]);
      const href = safeHref(text);
      if (!href || HIDDEN.test(m[1] + after) || !goesWhereItReads(href)) continue;
      part = { text, href };
    } else {
      // ids are written in capitals: `ft-12` in a branch name is not one
      if (m[2] !== m[2]!.toUpperCase()) continue;
      part = { text: m[2]!, id: m[2]! };
    }
    if (m.index > last) out.push({ text: src.slice(last, m.index) });
    out.push(part);
    last = m.index + part.text.length;
  }
  if (last < src.length) out.push({ text: src.slice(last) });
  return out;
}
