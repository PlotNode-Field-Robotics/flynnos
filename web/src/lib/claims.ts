// Sources differ (Codex C2, FT-1029): two claims about the same fact that give
// different values, from different sources. Found automatically, shown as its
// own amber flag until someone marks one disputed or resolves it.
//
// Claims have no ids or fact keys yet (C4), so "the same fact" is read from
// the words: two claims differ when
// - they come from different documents (a source's chapter or page note is
//   not a different document), and
// - they could apply to the same unit (no field where both name a value and
//   the values differ), and
// - they share a topic word (beyond common words), and
// - each gives a number with the same unit, and the numbers do not overlap.
// It only flags; it never changes a claim.
import type { ArticleClaim } from './item';

/** Units read from a claim, each to one spelling. */
const UNITS: [RegExp, string][] = [
  [/^(?:readings?\/s|\/s|per\s*s(?:econd)?|readings per second)$/i, 'per-s'],
  [/^(?:h|hr|hrs|hours?)$/i, 'h'],
  [/^(?:min|mins|minutes?)$/i, 'min'],
  [/^(?:s|sec|secs|seconds?)$/i, 's'],
  [/^(?:mah)$/i, 'mAh'],
  [/^(?:v)$/i, 'V'],
  [/^(?:mv)$/i, 'mV'],
  [/^(?:a)$/i, 'A'],
  [/^(?:ma)$/i, 'mA'],
  [/^(?:w)$/i, 'W'],
  [/^(?:kg)$/i, 'kg'],
  [/^(?:g)$/i, 'g'],
  [/^(?:mm)$/i, 'mm'],
  [/^(?:counts?)$/i, 'counts'],
  [/^(?:baud)$/i, 'baud'],
  [/^(?:hz)$/i, 'Hz'],
  [/^(?:khz)$/i, 'kHz'],
  [/^(?:mhz)$/i, 'MHz'],
  [/^(?:°c|c)$/i, 'C'],
  [/^(?:%)$/i, '%'],
];

const QTY = /(\d+(?:[.,]\d+)*)\s*((?:readings?\s*)?\/s|readings per second|per\s+second|[a-z%°]{1,8})/gi;

/** Every (unit, value) a claim names. */
export function quantities(text: string): Map<string, Set<number>> {
  const out = new Map<string, Set<number>>();
  for (const m of text.matchAll(QTY)) {
    const raw = (m[2] ?? '').trim();
    const unit = UNITS.find(([re]) => re.test(raw))?.[1];
    if (!unit) continue;
    const n = Number((m[1] ?? '').replace(/,(?=\d{3}\b)/g, '').replace(',', '.'));
    if (!Number.isFinite(n)) continue;
    if (!out.has(unit)) out.set(unit, new Set());
    out.get(unit)!.add(n);
  }
  return out;
}

const COMMON = new Set(
  'about above after again also and any are around back been before being below best both but can comes could each from gives has have here into its itself just like made make many more most much must not only other over page product says some such than that the their them then there these they this those through under until upon very what when where which while with within without would your manual model series'.split(
    ' ',
  ),
);

/** The topic words of a claim: longer words, cut to a 5-letter stem. */
export function topics(text: string): Set<string> {
  const out = new Set<string>();
  for (const w of text.toLowerCase().match(/[a-z]{4,}/g) ?? []) {
    if (!COMMON.has(w)) out.add(w.slice(0, 5));
  }
  return out;
}

/** The document a source names: the address or title, without its chapter or page note. */
export function documentOf(source: string | null): string {
  if (!source) return '';
  return source
    .replace(/\s*\((?:ch\.|chapter|p\.|page|fig|figure|appendix|section|note)[^)]*\)\s*$/i, '')
    .replace(/[#?].*$/, '')
    .trim()
    .toLowerCase();
}

const KEYS = ['model', 'hw_rev', 'firmware'] as const;

function sameUnit(a: ArticleClaim, b: ArticleClaim): boolean {
  return KEYS.every((k) => !a.applies[k] || !b.applies[k] || a.applies[k] === b.applies[k]);
}

/** One disagreement: the two claims (by place in the list) and the unit they disagree on. */
export interface Differ {
  a: number;
  b: number;
  unit: string;
}

/** Every pair of claims whose sources differ about one fact. Disputed claims are already flagged and are left out. */
export function sourcesDiffer(claims: readonly ArticleClaim[]): Differ[] {
  const info = claims.map((c) => ({ q: quantities(c.text), t: topics(c.text), d: documentOf(c.source) }));
  const out: Differ[] = [];
  for (let i = 0; i < claims.length; i++) {
    for (let j = i + 1; j < claims.length; j++) {
      const a = claims[i]!;
      const b = claims[j]!;
      const x = info[i]!;
      const y = info[j]!;
      if (a.mark === 'disputed' || b.mark === 'disputed') continue;
      if (!x.d || !y.d || x.d === y.d) continue;
      if (!sameUnit(a, b)) continue;
      if (![...x.t].some((w) => y.t.has(w))) continue;
      for (const [unit, xs] of x.q) {
        const ys = y.q.get(unit);
        if (!ys) continue;
        if (![...xs].some((v) => ys.has(v))) {
          out.push({ a: i, b: j, unit });
          break;
        }
      }
    }
  }
  return out;
}
