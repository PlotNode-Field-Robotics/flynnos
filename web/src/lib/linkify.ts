// Ticket ids, decision ids and web addresses inside plain text (FT-1677).
// The text stays text: it is only cut into pieces, and a piece that is one of
// these carries where it goes. Nothing is read as markup.

import { safeHref } from './markdown';

export interface LinkPart {
  text: string;
  /** The record this piece names (`FT-12`, `F-058`, `D-90`). */
  id?: string;
  /** The web address this piece is. */
  href?: string;
}

// an address first, so an id inside one stays part of it
const FIND = /(https?:\/\/[^\s<>"'`]{1,2000})|(?<![\w-])((?:FT|F|D)-[0-9]{1,12})(?![\w-])/gi;

/** An address without the punctuation of the sentence around it. */
function trimUrl(url: string): string {
  let u = url;
  for (;;) {
    const last = u.at(-1)!;
    const open = last === ')' ? '(' : last === ']' ? '[' : last === '}' ? '{' : null;
    const unpaired = open !== null && u.split(open).length < u.split(last).length;
    if (!unpaired && !'.,;:!?*'.includes(last)) return u;
    u = u.slice(0, -1);
  }
}

export function linkParts(src: string): LinkPart[] {
  const out: LinkPart[] = [];
  let last = 0;
  for (const m of src.matchAll(FIND)) {
    let part: LinkPart;
    if (m[1] !== undefined) {
      const text = trimUrl(m[1]);
      const href = safeHref(text);
      if (!href) continue;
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
