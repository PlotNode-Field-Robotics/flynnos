// A comment as its writer typed it (FT-2010). Comments hold pasted logs and
// commands, so nothing is reshaped: no headings, lists or italics, every space
// and line end stays. Only **bold**, `code`, fenced blocks and links are read,
// and each only when it cannot be something else.

import { linkHref } from './markdown';

export type CommentPart =
  | { t: 'text'; text: string }
  | { t: 'code'; text: string }
  | { t: 'pre'; text: string }
  | { t: 'strong'; text: string }
  /** `host` is set when the words do not say where the link goes. */
  | { t: 'link'; text: string; href: string; host?: string };

// bounded, and never across a line. The stars of bold touch no word, path or
// space on the wrong side, so `**/*.log` and `2**8` stay as typed
const INLINE =
  /`([^`\n]{1,300})`|(?<![\w*/\\])\*\*(?![\s*])([^*\n]{1,300})(?<!\s)\*\*(?![\w*/\\])|\[([^[\]\n]{1,300})\]\(([^)\s]{1,2000})\)/g;

/** A fence line: three backticks and at most a language name. */
const FENCE = /^```[\w+-]{0,30}[ \t]*$/;

function inline(src: string, out: CommentPart[]) {
  let last = 0;
  for (const m of src.matchAll(INLINE)) {
    let part: CommentPart;
    if (m[1] !== undefined) part = { t: 'code', text: m[1] };
    else if (m[2] !== undefined) part = { t: 'strong', text: m[2] };
    else {
      const text = m[3] ?? '';
      const href = linkHref(m[4] ?? '');
      // a refused link stays as typed, so the address can be read
      if (!href) continue;
      const host = href.startsWith('/') ? '' : new URL(href).hostname;
      part = { t: 'link', text, href, host: host && text !== href && text !== host ? host : undefined };
    }
    if (m.index > last) out.push({ t: 'text', text: src.slice(last, m.index) });
    out.push(part);
    last = m.index + m[0].length;
  }
  if (last < src.length) out.push({ t: 'text', text: src.slice(last) });
}

export function commentParts(src: string): CommentPart[] {
  const lines = src.replace(/\r\n?/g, '\n').split('\n');
  const out: CommentPart[] = [];
  let from = 0;
  /** The plain lines before line `to`, with the line end that divides them from a block. */
  const flush = (to: number) => {
    if (to > from) inline(lines.slice(from, to).join('\n'), out);
  };
  /** The next fence line at or after `i`, or -1: looked for once, however many openers there are. */
  const closers = lines.flatMap((l, i) => (/^```[ \t]*$/.test(l) ? [i] : []));
  let c = 0;
  for (let i = 0; i < lines.length; i++) {
    if (!FENCE.test(lines[i]!)) continue;
    while (c < closers.length && closers[c]! <= i) c++;
    const end = closers[c];
    // no closing line: the backticks are just text
    if (end === undefined) break;
    flush(i);
    out.push({ t: 'pre', text: lines.slice(i + 1, end).join('\n') });
    i = end;
    from = end + 1;
  }
  flush(lines.length);
  return out;
}
