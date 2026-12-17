// Codex C7 (FT-1034): PDFs on an article. Their pages are drawn by the
// server's jailed preview worker (/api/v1/blob/<hex>?page=N&w=400|1200, with
// the page count in X-Page-Count), and a claim's source can open the PDF it
// came from, at its page when the source names one. Nothing here guesses a
// page that the source does not say: no page number, page 1.
import { blobHref, type ArticleFile } from './item';

/** Is this attached file a PDF (the type the server sniffed at upload)? */
export function isPdf(f: Pick<ArticleFile, 'mime'>): boolean {
  return (f.mime.split(';')[0]?.trim().toLowerCase() ?? '') === 'application/pdf';
}

/** The address of page `page` of a PDF drawn `w` pixels wide. */
export function pageHref(hex: string, page: number, w: 400 | 1200): string {
  return `${blobHref(hex)}?page=${page}&w=${w}`;
}

/** The page a source names (`p. 12`, `page 12`, `pp. 12-14` gives 12), or null. */
export function pageOf(source: string): number | null {
  const m = /\b(?:pp?\.|pages?)\s*(\d{1,5})\b/i.exec(source);
  if (!m) return null;
  const n = Number(m[1]);
  return n >= 1 && n <= 20_000 ? n : null;
}

// words that say nothing about which document it is
const COMMON = new Set(['pdf', 'the', 'and', 'for', 'series', 'digital', 'file', 'cms', 'portal', 'saas', 'http', 'https', 'www', 'com', 'download']);

function words(s: string): Set<string> {
  let t = s;
  try {
    t = decodeURIComponent(s);
  } catch {
    // keep it as written
  }
  return new Set(
    t
      .toLowerCase()
      .split(/[^a-z0-9]+/)
      .filter((w) => w.length >= 4 && !COMMON.has(w) && !/^\d+$/.test(w)),
  );
}

/**
 * The attached PDF a claim's source names: its file name written in the
 * source (`manual.pdf p. 4`), or, for a web address, the one PDF whose name
 * shares at least two words with the address's last part (a download link to
 * the same manual). Several equally good matches name none.
 */
export function pdfFor(source: string, files: readonly ArticleFile[]): ArticleFile | null {
  const pdfs = files.filter(isPdf);
  if (!pdfs.length) return null;
  const low = source.toLowerCase();
  const named = pdfs.filter((f) => low.includes(f.name.toLowerCase()));
  if (named.length === 1) return named[0] ?? null;
  const url = /https?:\/\/\S+/.exec(source)?.[0];
  if (!url) return null;
  const last = url.split(/[?#]/)[0]?.split('/').pop() ?? '';
  if (!/\.pdf$/i.test(last)) return null;
  const have = words(last);
  let best: ArticleFile | null = null;
  let bestN = 1;
  let tie = false;
  for (const f of pdfs) {
    const n = [...words(f.name)].filter((w) => have.has(w)).length;
    if (n > bestN) {
      best = f;
      bestN = n;
      tie = false;
    } else if (n === bestN && best) {
      tie = true;
    }
  }
  return tie ? null : best;
}
