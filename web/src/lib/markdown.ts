// A small, safe Markdown reader for article bodies. It turns text into a plain
// tree of blocks and spans; the page draws that tree with ordinary elements.
// Nothing here makes HTML: markup in the text stays characters, and a link is
// kept only when its address is http, https or one of our own /i/ pages.

export type Span =
  | { t: 'text'; text: string }
  | { t: 'code'; text: string }
  | { t: 'strong'; text: string }
  | { t: 'em'; text: string }
  | { t: 'link'; text: string; href: string };

export type Block =
  | { t: 'h'; level: 1 | 2 | 3; spans: Span[] }
  | { t: 'p'; spans: Span[] }
  | { t: 'ul'; items: Span[][] }
  | { t: 'ol'; items: Span[][] }
  | { t: 'quote'; spans: Span[] }
  | { t: 'pre'; text: string };

/** An address a link may point to: http(s) or an item page of ours. */
export function safeHref(href: string): string | null {
  const h = href.trim();
  if (/^https?:\/\/[^\s<>"'\p{Cc}]{1,2000}$/iu.test(h)) return h;
  if (/^\/i\/[A-Z]{1,3}-[0-9]{1,12}$/.test(h)) return h;
  return null;
}

// Every pattern is bounded, so a long run of unmatched markers costs at most
// (length x bound) steps and can never freeze the page.
const INLINE =
  /`([^`]{1,300})`|\*\*([^*]{1,300})\*\*|(?<![\w*])\*([^*\s][^*]{0,299})\*(?![\w*])|\[([^[\]]{1,300})\]\(([^)\s]{1,500})\)/g;

/** The longest piece handed to the inline pattern at once. */
const CHUNK = 2000;
/** The most blocks one body is turned into; the rest is left out. */
export const MAX_BLOCKS = 3000;

/** Inline spans of one line or paragraph (long text is read in pieces). */
export function inline(src: string): Span[] {
  if (src.length <= CHUNK) return inlineChunk(src);
  const out: Span[] = [];
  for (let at = 0; at < src.length; at += CHUNK) out.push(...inlineChunk(src.slice(at, at + CHUNK)));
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
      const href = safeHref(m[5] ?? '');
      // an unsafe address keeps its words and drops the link
      out.push(href ? { t: 'link', text: m[4] ?? '', href } : { t: 'text', text: m[4] ?? '' });
    }
    last = at + m[0].length;
  }
  if (last < src.length) out.push({ t: 'text', text: src.slice(last) });
  return out;
}

/** Blocks of a whole body. Headings, lists, quotes, fenced code, paragraphs. */
export function blocks(src: string): Block[] {
  const lines = src.replace(/\r\n?/g, '\n').split('\n');
  const out: Block[] = [];
  let para: string[] = [];
  let list: { kind: 'ul' | 'ol'; items: Span[][] } | null = null;
  let quote: string[] = [];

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
    if (list || quote.length) flush();
    para.push(line.trim());
  }
  flush();
  return out;
}
