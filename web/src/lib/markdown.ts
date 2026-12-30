// A small, safe Markdown reader for article bodies. It turns text into a plain
// tree of blocks and spans; the page draws that tree with ordinary elements.
// Nothing here makes HTML: markup in the text stays characters, and a link is
// kept only when its address is http, https or one of our own item or help pages.

export type Span =
  | { t: 'text'; text: string }
  | { t: 'code'; text: string }
  | { t: 'strong'; text: string }
  | { t: 'em'; text: string }
  | { t: 'link'; text: string; href: string }
  | { t: 'br' };

/** How a table column lines up (from the colons in its `---` row). */
export type Align = 'left' | 'center' | 'right';

export type Block =
  | { t: 'h'; level: 1 | 2 | 3; spans: Span[] }
  | { t: 'p'; spans: Span[] }
  | { t: 'ul'; items: Span[][] }
  | { t: 'ol'; items: Span[][] }
  | { t: 'quote'; spans: Span[] }
  | { t: 'pre'; text: string }
  | { t: 'table'; align: Align[]; head: Span[][]; rows: Span[][][] }
  /** One or more pictures on lines of their own (`![caption](file:name.jpg)`), side by side. */
  | { t: 'figs'; items: Figure[] }
  /** A `:::gallery` block: a grid of pictures. */
  | { t: 'gallery'; items: Figure[] };

/** A picture named by an attached file's name; the page finds the file (Codex C1, FT-1028). */
export interface Figure {
  /** The attachment's file name, as written after `file:`. */
  file: string;
  /** The caption text (plain words: shown as text, never as markup). */
  caption: string;
}

/** Options for {@link blocks}. */
export interface BlockOptions {
  /**
   * Read picture lines (`![caption](file:name.jpg)`) and `:::gallery` blocks.
   * Only the article reader asks for them; every other page reads such lines
   * as plain text, as before.
   */
  figures?: boolean;
}

/** A whole line that is one picture: `![caption](file:name.jpg)`. Bounded, like every pattern here. */
const FIGURE = /^\s*!\[([^[\]]{0,300})\]\(file:([^\s()/\\]{1,200})\)\s*$/;

/** The picture a line names, or null when the line is not a picture line. */
export function figureOf(line: string): Figure | null {
  const m = FIGURE.exec(line);
  if (!m) return null;
  // a space in a file name is written %20, as in any link
  let file = m[2] ?? '';
  try {
    file = decodeURIComponent(file);
  } catch {
    // not valid percent text: the name as written
  }
  return { file, caption: (m[1] ?? '').trim() };
}

/** A Markdown link's address, or null: one that does not go where it reads is refused too. */
export function linkHref(src: string): string | null {
  const href = safeHref(src);
  if (!href || href.startsWith('/')) return href;
  return !HIDDEN.test(src) && goesWhereItReads(href) ? href : null;
}

/** An address a link may point to: http(s), or an item, help or bench-guide page of ours. */
export function safeHref(href: string): string | null {
  const h = href.trim();
  if (/^https?:\/\/[^\s<>"'\p{Cc}]{1,2000}$/iu.test(h)) return h;
  if (/^\/i\/[A-Z]{1,3}-[0-9]{1,12}$/.test(h)) return h;
  if (/^\/help\?p=[A-Za-z0-9._-]{1,100}\/[A-Za-z0-9._-]{1,100}$/.test(h)) return h;
  if (/^\/guides(?:\?g=[a-z0-9-]{1,64}(?:&t=[a-z0-9-]{1,32})?)?$/.test(h)) return h;
  return null;
}

// characters that are not seen (direction marks, joiners) can make one site read like another
export const HIDDEN = /\p{Cf}/u;

/** Whether the site the text shows is where a browser would go. The platform's own parser decides. */
export function goesWhereItReads(text: string): boolean {
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return false;
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') return false;
  if (url.username || url.password) return false;
  // right after `//` stands the host the parser found, and then the host ends
  const start = `${url.protocol}//${url.hostname}`;
  if (text.slice(0, start.length).toLowerCase() !== start.toLowerCase()) return false;
  return ['', '/', '?', '#', ':'].includes(text.charAt(start.length));
}

// Every pattern is bounded, so a long run of unmatched markers costs at most
// (length x bound) steps and can never freeze the page.
const INLINE =
  /`([^`]{1,300})`|\*\*([^*]{1,300})\*\*|(?<![\w*])\*([^*\s][^*]{0,299})\*(?![\w*])|\[([^[\]]{1,300})\]\(([^)\s]{1,2000})\)/g;

/** The longest piece handed to the inline pattern at once. */
const CHUNK = 2000;
/** The most blocks one body is turned into; the rest is left out. */
export const MAX_BLOCKS = 3000;
/** The most columns a table may have; a wider one stays plain text. */
const MAX_COLS = 50;
/** The most cells drawn in all tables of one body; rows past it are shown as plain text. */
const MAX_CELLS = 20_000;

/**
 * Inline spans of one line or paragraph. Long text is read in pieces, cut at a
 * space, and the plain text on both sides of a cut is joined again, so an id or
 * an address is never read in halves (FT-2010).
 */
export function inline(src: string): Span[] {
  if (src.length <= CHUNK) return inlineChunk(src);
  const out: Span[] = [];
  for (let at = 0; at < src.length; ) {
    let end = Math.min(src.length, at + CHUNK);
    if (end < src.length) {
      const space = src.lastIndexOf(' ', end - 1);
      if (space > at + CHUNK / 2) end = space + 1;
    }
    for (const span of inlineChunk(src.slice(at, end))) {
      const prev = out.at(-1);
      if (span.t === 'text' && prev?.t === 'text') prev.text += span.text;
      else out.push(span);
    }
    at = end;
  }
  return out;
}

function inlineChunk(src: string): Span[] {
  const out: Span[] = [];
  let last = 0;
  for (const m of src.matchAll(INLINE)) {
    const at = m.index;
    if (at > last) out.push({ t: 'text', text: src.slice(last, at) });
    if (m[1] !== undefined) out.push({ t: 'code', text: m[1] });
    else if (m[2] !== undefined) out.push({ t: 'strong', text: m[2] });
    else if (m[3] !== undefined) out.push({ t: 'em', text: m[3] });
    else {
      const href = linkHref(m[5] ?? '');
      // an unsafe address keeps its words and drops the link
      out.push(href ? { t: 'link', text: m[4] ?? '', href } : { t: 'text', text: m[4] ?? '' });
    }
    last = at + m[0].length;
  }
  if (last < src.length) out.push({ t: 'text', text: src.slice(last) });
  return out;
}

/** The cells of one table line: split at each `|` that has no backslash before it. */
function cells(line: string): string[] {
  let s = line.trim();
  if (s.startsWith('|')) s = s.slice(1);
  const out: string[] = [];
  let cell = '';
  for (let i = 0; i < s.length; i++) {
    if (s[i] === '\\' && s[i + 1] === '|') {
      cell += '|';
      i++;
    } else if (s[i] === '|') {
      out.push(cell.trim());
      cell = '';
    } else cell += s[i];
  }
  // text after the last bar is a cell too; a closing bar adds none
  if (cell.trim() !== '') out.push(cell.trim());
  return out;
}

/** The words of one cell; `<br>` in it, the usual way to write a new line there, is one. */
function cellSpans(text: string): Span[] {
  return text.split(/<br ?\/?>/i).flatMap((part, i): Span[] => (i ? [{ t: 'br' }, ...inline(part.trim())] : inline(part.trim())));
}

/** The columns of a table whose heading is `head` and whose next line is `rule`, or null when it is no table. */
function tableStart(head: string, rule: string): { head: string[]; align: Align[] } | null {
  if (!head.includes('|') || !rule.includes('|') || !/^[\s|:-]+$/.test(rule)) return null;
  const marks = cells(rule);
  if (marks.length > MAX_COLS || !marks.every((m) => /^:?-+:?$/.test(m))) return null;
  const names = cells(head);
  if (names.length !== marks.length) return null;
  const align = marks.map((m): Align => (!m.endsWith(':') ? 'left' : m.startsWith(':') ? 'center' : 'right'));
  return { head: names, align };
}

/** A line that begins another kind of block, so it ends a table. */
const OTHER = /^\s*(?:```|>|#{1,3}\s|[-*+]\s|\d+[.)]\s)/;

/** The most pictures one gallery or one row of figures holds; more start a new one. */
const MAX_FIGS = 60;

/** Blocks of a whole body. Headings, lists, quotes, fenced code, tables, paragraphs (and pictures, when asked). */
export function blocks(src: string, opts: BlockOptions = {}): Block[] {
  const lines = src.replace(/\r\n?/g, '\n').split('\n');
  const out: Block[] = [];
  let para: string[] = [];
  let list: { kind: 'ul' | 'ol'; items: Span[][] } | null = null;
  let quote: string[] = [];
  let drawn = 0;

  const flush = () => {
    if (para.length) out.push({ t: 'p', spans: inline(para.join(' ')) });
    if (list) out.push({ t: list.kind, items: list.items });
    if (quote.length) out.push({ t: 'quote', spans: inline(quote.join(' ')) });
    para = [];
    list = null;
    quote = [];
  };

  for (let i = 0; i < lines.length && out.length < MAX_BLOCKS; i++) {
    const line = lines[i] ?? '';
    if (/^\s*```/.test(line)) {
      flush();
      const code: string[] = [];
      for (i++; i < lines.length && !/^\s*```/.test(lines[i] ?? ''); i++) code.push(lines[i] ?? '');
      out.push({ t: 'pre', text: code.join('\n') });
      continue;
    }
    if (line.trim() === '') {
      flush();
      continue;
    }
    if (opts.figures && /^\s*:::\s*gallery\s*$/i.test(line)) {
      flush();
      // up to the closing `:::` (or the end): picture lines; any other line is kept as text after it
      const items: Figure[] = [];
      const rest: string[] = [];
      for (i++; i < lines.length && !/^\s*:::\s*$/.test(lines[i] ?? ''); i++) {
        const l = lines[i] ?? '';
        const f = figureOf(l);
        if (f && items.length < MAX_FIGS) items.push(f);
        else if (l.trim() !== '') rest.push(l.trim());
      }
      if (items.length) out.push({ t: 'gallery', items });
      if (rest.length) out.push({ t: 'p', spans: inline(rest.join(' ')) });
      continue;
    }
    const fig = opts.figures ? figureOf(line) : null;
    if (fig) {
      flush();
      const items: Figure[] = [fig];
      // the next picture lines join this one: a row of figures side by side
      while (items.length < MAX_FIGS && i + 1 < lines.length) {
        const next = figureOf(lines[i + 1] ?? '');
        if (!next) break;
        items.push(next);
        i++;
      }
      out.push({ t: 'figs', items });
      continue;
    }
    const h = /^(#{1,3})\s+(.*\S)\s*$/.exec(line);
    if (h) {
      flush();
      out.push({ t: 'h', level: (h[1] ?? '#').length as 1 | 2 | 3, spans: inline(h[2] ?? '') });
      continue;
    }
    const li = /^\s*(?:([-*+])|(\d+)[.)])\s+(.*)$/.exec(line);
    if (li) {
      const kind = li[1] ? 'ul' : 'ol';
      if (para.length || quote.length || (list && list.kind !== kind)) flush();
      list ??= { kind, items: [] };
      list.items.push(inline(li[3] ?? ''));
      continue;
    }
    const q = /^\s*>\s?(.*)$/.exec(line);
    if (q) {
      if (para.length || list) flush();
      quote.push(q[1] ?? '');
      continue;
    }
    const table = tableStart(line, lines[i + 1] ?? '');
    if (table) {
      flush();
      const cols = table.align.length;
      const rows: Span[][][] = [];
      const rest: string[] = [];
      drawn += cols;
      for (i += 2; i < lines.length; i++) {
        const row = lines[i] ?? '';
        if (!row.includes('|') || OTHER.test(row)) break;
        if (drawn + cols > MAX_CELLS) {
          rest.push(row);
          continue;
        }
        drawn += cols;
        const got = cells(row);
        rows.push(table.align.map((_, c) => cellSpans(got[c] ?? '')));
      }
      i--; // the line that ended it is read next
      out.push({ t: 'table', align: table.align, head: table.head.map(cellSpans), rows });
      if (rest.length) out.push({ t: 'pre', text: rest.join('\n') });
      continue;
    }
    if (list || quote.length) flush();
    para.push(line.trim());
  }
  flush();
  return out;
}
