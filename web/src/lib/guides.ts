// Bench guides (FT-1038): step-by-step setups for an instrument, drawn over a
// picture of its panels. Each guide is one data file in web/src/guides/<id>.json
// with its panel pictures beside it; adding an instrument (the KM003C, a PD
// trigger) adds files there and edits nothing here. No guide reads the server:
// the steps are the manual's, shipped with the app.

/** One panel picture of the instrument (front, back). */
export interface GuideSide {
  /** A file name in web/src/guides. */
  image: string;
  /** Width over height of the picture. */
  aspect: number;
  /** The word on the side switch: Front, Back. */
  label: string;
  alt: string;
  caption: string;
}

/** A key, jack or port on a panel: a box in percent of the picture. */
export interface GuideSpot {
  side: string;
  /** left, top, width, height, in percent of the picture. */
  box: [number, number, number, number];
  round?: boolean;
  name: string;
  /** What it does, in the manual's words. */
  what: string;
  /** Where the manual says so. */
  source: string;
}

/** A reading typed in by hand and checked against a range. */
export interface GuideCheck {
  id: string;
  label: string;
  lo: number;
  hi: number;
  unit: string;
  /** What to check when the reading is outside the range (a general line when absent). */
  hint?: string;
}

export interface GuideStep {
  side: string;
  /** The spots this step lights (ids in `spots`). */
  spots: string[];
  /** The one thing to do. */
  text: string;
  /** Why, and what to expect. `**words**` is drawn bold. */
  why: string;
  /** A sketch of the screen drawn over the `screen_spot`. */
  screen?: { reading: string; unit: string; range: string };
  check?: GuideCheck;
  /** The last step: shows the copy line (`summary`). */
  final?: boolean;
}

export interface GuideTest {
  id: string;
  name: string;
  /** A few words under the name. */
  tag: string;
  /** The safety line; `**words**` is drawn bold. */
  safety: string;
  /** A step, or the name of a shared one in `common`. */
  steps: (GuideStep | string)[];
}

/**
 * Where a live reading would come from. Not built yet (FT-1038 later step):
 * every guide says `null` today and the page draws no live line. When SAW's
 * readings reach the Portal, a guide names its instrument here and the step
 * card shows the reading beside the expected value (see `liveFor`).
 */
export interface GuideLive {
  source: 'saw';
  instrument: string;
}

export interface Guide {
  id: string;
  /** The page heading. */
  name: string;
  /** The instrument, in one line (the list of guides). */
  instrument: string;
  /** A short name for it in running text: "the meter", "Explore the meter". */
  short: string;
  /** Its Codex article, linked from the page. */
  codex?: string;
  intro: string;
  live: GuideLive | null;
  sides: Record<string, GuideSide>;
  /** The spot the screen sketch is drawn over. */
  screen_spot?: string;
  spots: Record<string, GuideSpot>;
  common: Record<string, GuideStep>;
  tests: GuideTest[];
  /** The line the final step offers to copy: `{id}` is a check's typed value and verdict. */
  summary?: { test: string; text: string };
  sources: string[];
}

const files = import.meta.glob<Guide>('../guides/*.json', { eager: true, import: 'default' });
const pictures = import.meta.glob<string>('../guides/*.{jpg,png,webp,svg}', {
  eager: true,
  query: '?url',
  import: 'default',
});

/** Every guide, by name. */
export const GUIDES: Guide[] = Object.values(files).sort((a, b) => a.name.localeCompare(b.name));

export function guideOf(id: string | null): Guide | undefined {
  return GUIDES.find((g) => g.id === id);
}

/** The address of a guide picture (a hashed file of the build). */
export function pictureUrl(file: string): string {
  return pictures[`../guides/${file}`] ?? '';
}

/** A test's steps with the shared ones filled in. */
export function stepsOf(g: Guide, t: GuideTest): GuideStep[] {
  return t.steps.map((s) => {
    if (typeof s !== 'string') return s;
    const c = g.common[s];
    if (!c) throw new Error(`guide ${g.id}: no shared step ${JSON.stringify(s)}`);
    return c;
  });
}

/** `**bold**` runs of a line: [text, bold] pairs. Nothing else is markup. */
export function boldRuns(s: string): { text: string; bold: boolean }[] {
  return s
    .split('**')
    .map((text, i) => ({ text, bold: i % 2 === 1 }))
    .filter((r) => r.text !== '');
}

export type Verdict = { kind: 'ok' | 'bad'; text: string } | null;

/** What a typed reading says against a check. */
export function verdict(c: GuideCheck, raw: string | undefined): Verdict {
  const v = (raw ?? '').replace(',', '.').trim();
  if (!v) return null;
  const n = Number(v);
  if (!Number.isFinite(n)) return { kind: 'bad', text: 'Type just the number, like 1.0012' };
  if (n >= c.lo && n <= c.hi) return { kind: 'ok', text: `Pass: ${v} ${c.unit} is inside ${c.lo} to ${c.hi}.` };
  return {
    kind: 'bad',
    text: `Outside ${c.lo} to ${c.hi} ${c.unit}. ${c.hint ?? `Check the probes and that the unit on screen is ${c.unit}. Then tell Claude.`}`,
  };
}

/** The copy line of the final step, with each check's typed value and verdict filled in. */
export function summaryOf(g: Guide, vals: Record<string, string>): string {
  if (!g.summary) return '';
  const t = g.tests.find((x) => x.id === g.summary!.test);
  const checks = t ? stepsOf(g, t).flatMap((s) => (s.check ? [s.check] : [])) : [];
  return g.summary.text.replace(/\{([a-z0-9_-]{1,32})\}/g, (_, id: string) => {
    const c = checks.find((x) => x.id === id);
    const v = (vals[id] ?? '').trim();
    if (!c || !v) return 'not entered';
    const n = Number(v.replace(',', '.'));
    return `${v} ${c.unit} (${n >= c.lo && n <= c.hi ? 'pass' : 'outside the range'})`;
  });
}

/** A reading taken from the instrument by SAW. */
export interface LiveReading {
  value: string;
  unit: string;
  at_ms: number;
}

/**
 * The instrument's live reading: always null until SAW's readings reach the
 * Portal (FT-1038 later step). The step card already asks for it and draws a
 * line under the step when it gets one, so wiring it up changes only this
 * function (and the guide's `live` field).
 */
export function liveFor(g: Guide): LiveReading | null {
  if (!g.live) return null;
  return null;
}

/** How the picture sits in its frame: frame height, picture width, offset (px). */
export interface Framing {
  height: number;
  width: number;
  x: number;
  y: number;
}

/**
 * Fit the picture to a frame `frameW` px wide. Whole: the full picture.
 * Close-up: zoomed on the box around `spots` (at most 2.6x on a phone, 1.8x
 * wider), kept inside the picture's edges.
 */
export function frame(aspect: number, frameW: number, spots: GuideSpot[], close: boolean): Framing {
  const box: [number, number, number, number] =
    spots.length === 0
      ? [0, 0, 100, 100]
      : [
          Math.min(...spots.map((s) => s.box[0])),
          Math.min(...spots.map((s) => s.box[1])),
          Math.max(...spots.map((s) => s.box[0] + s.box[2])),
          Math.max(...spots.map((s) => s.box[1] + s.box[3])),
        ];
  const [l, t, r, b] = box;
  let z = 1;
  let h = frameW / aspect;
  if (close && spots.length > 0) {
    h = Math.max(frameW * 0.62, 230);
    const bw = (r - l) / 100;
    const bh = (b - t) / 100;
    z = Math.max(1, Math.min(frameW < 560 ? 2.6 : 1.8, 0.86 / bw, (0.84 * h * aspect) / (bh * frameW)));
    h = Math.min(h, (frameW * z) / aspect);
  }
  const width = frameW * z;
  const ih = width / aspect;
  const cx = (l + r) / 200;
  const cy = (t + b) / 200;
  return {
    height: h,
    width,
    x: Math.min(0, Math.max(frameW - width, frameW / 2 - cx * width)),
    y: Math.min(0, Math.max(h - ih, h / 2 - cy * ih)),
  };
}
