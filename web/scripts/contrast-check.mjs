// Contrast check (CI: `npm run contrast`). Reads the colour tokens of every
// theme from src/styles/themes.css and computes the WCAG 2.x contrast ratio of
// each pair the UI actually draws:
//
//   - body text pairs must reach 4.5:1
//   - large text and UI parts (focus ring, selected-state outline) 3:1
//
// Pure Node, no dependency. Translucent colours (the -soft tints and borders)
// are composited over the surface under them first, as the browser does.
//
// It also keeps the three places that list the themes in step: themes.css,
// public/theme-init.js (runs before first paint) and src/lib/appearance.svelte.ts.
// Exit code 1 on any failure; the table is printed either way.

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');

// ---- colour maths (WCAG 2.x) ----

/** '#rgb', '#rrggbb', 'rgb(r g b)', 'rgb(r g b / a)' -> {r,g,b,a} (0..255, a 0..1) */
export function parseColor(text) {
  const t = text.trim().toLowerCase();
  let m = /^#([0-9a-f]{3})$/.exec(t);
  if (m) {
    const [r, g, b] = [...m[1]].map((c) => parseInt(c + c, 16));
    return { r, g, b, a: 1 };
  }
  m = /^#([0-9a-f]{6})$/.exec(t);
  if (m) {
    const n = parseInt(m[1], 16);
    return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255, a: 1 };
  }
  m = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:\s*[/,]\s*([\d.]+%?))?\s*\)$/.exec(t);
  if (m) {
    let a = 1;
    if (m[4] !== undefined) a = m[4].endsWith('%') ? parseFloat(m[4]) / 100 : parseFloat(m[4]);
    return { r: +m[1], g: +m[2], b: +m[3], a };
  }
  throw new Error(`cannot read colour: ${text}`);
}

/** Draw `top` over the opaque `under`. */
export function over(top, under) {
  const a = top.a;
  return {
    r: top.r * a + under.r * (1 - a),
    g: top.g * a + under.g * (1 - a),
    b: top.b * a + under.b * (1 - a),
    a: 1,
  };
}

export function luminance({ r, g, b }) {
  const ch = (v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b);
}

export function ratio(fg, bg) {
  const [hi, lo] = [luminance(fg), luminance(bg)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

// ---- reading the theme blocks ----

/** { themeId: { '--token': 'value' } }; the default block is field-kit and the others inherit nothing. */
export function readThemes(css) {
  const themes = {};
  const clean = css.replace(/\/\*[\s\S]*?\*\//g, '');
  for (const m of clean.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const ids = [...m[1].matchAll(/data-theme=['"]([a-z0-9-]+)['"]/g)].map((x) => x[1]);
    if (ids.length === 0) continue;
    const tokens = {};
    for (const d of m[2].matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/g)) tokens[d[1]] = d[2].trim();
    for (const id of ids) themes[id] = { ...themes[id], ...tokens };
  }
  return themes;
}

// text on surfaces: body text needs 4.5, UI parts and large text 3
const SURFACES = ['--ink', '--ink-2', '--ink-3', '--page', '--page-2'];
const TEXT = ['--text', '--text-dim', '--text-faint'];
const MEANING = ['--live', '--needs', '--up', '--down'];
// ticket status pills (FT-655): drawn as text on the surfaces
const STATUS = ['--todo', '--doing'];
const SOFT = { '--live': '--live-soft', '--needs': '--needs-soft', '--up': '--up-soft', '--down': '--down-soft' };

/** Every pair for one theme: { name, ratio, min }. */
export function pairs(tokens) {
  const get = (name) => {
    if (!(name in tokens)) throw new Error(`token ${name} is missing`);
    return parseColor(tokens[name]);
  };
  const out = [];
  for (const s of SURFACES) {
    const bg = get(s);
    for (const t of TEXT) out.push({ name: `${t} on ${s}`, ratio: ratio(get(t), bg), min: 4.5 });
    for (const t of MEANING) {
      // meaning colours are drawn as text (a chip, a number) and as a mark
      out.push({ name: `${t} text on ${s}`, ratio: ratio(get(t), bg), min: 4.5 });
      // on its own tint (a chip): tint over the surface, text over that
      const chip = over(get(SOFT[t]), bg);
      out.push({ name: `${t} text on ${SOFT[t]} over ${s}`, ratio: ratio(get(t), chip), min: 4.5 });
    }
    for (const t of STATUS) out.push({ name: `${t} text on ${s}`, ratio: ratio(get(t), bg), min: 4.5 });
    // the focus ring and a selected control's outline must be seen against the surface
    out.push({ name: `focus ring (--live) against ${s}`, ratio: ratio(get('--live'), bg), min: 3 });
    // a selected control: text on the live tint
    const sel = over(get('--live-soft'), bg);
    out.push({ name: `--text on --live-soft over ${s}`, ratio: ratio(get('--text'), sel), min: 4.5 });
  }
  // the primary button, and its hover
  out.push({ name: '--on-live on --live (primary button)', ratio: ratio(get('--on-live'), get('--live')), min: 4.5 });
  out.push({ name: '--on-live on --live-hover (primary button, hover)', ratio: ratio(get('--on-live'), get('--live-hover')), min: 4.5 });
  // glass surfaces carry text over the page: text on the solid fallback
  out.push({ name: '--text on --glass-solid', ratio: ratio(get('--text'), get('--glass-solid')), min: 4.5 });
  out.push({ name: '--text-dim on --glass-solid', ratio: ratio(get('--text-dim'), get('--glass-solid')), min: 4.5 });
  return out;
}

// ---- keeping the three lists in step ----

function ids(text, re) {
  return [...text.matchAll(re)].map((m) => m[1]).sort();
}

export function driftProblems(css, initJs, appearanceTs) {
  const problems = [];
  const fromCss = Object.keys(readThemes(css)).sort();
  const fromInit = ids(initJs.slice(initJs.indexOf('var THEMES'), initJs.indexOf('};', initJs.indexOf('var THEMES'))), /^\s*'?([a-z-]+)'?:\s*'#/gm);
  const fromTs = ids(appearanceTs.slice(appearanceTs.indexOf('export const THEMES'), appearanceTs.indexOf('] as const')), /id: '([a-z-]+)'/g);
  const same = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
  if (!same(fromCss, fromInit)) problems.push(`themes.css has [${fromCss}] but theme-init.js has [${fromInit}]`);
  if (!same(fromCss, fromTs)) problems.push(`themes.css has [${fromCss}] but appearance.svelte.ts has [${fromTs}]`);
  // the browser-bar colours must match --theme-color
  const themes = readThemes(css);
  for (const id of fromCss) {
    const want = themes[id]['--theme-color']?.toLowerCase();
    const re = new RegExp(`'?${id}'?:\\s*'(#[0-9a-fA-F]{6})'`);
    const got = re.exec(initJs)?.[1]?.toLowerCase();
    if (want && got && want !== got) problems.push(`${id}: --theme-color ${want} but theme-init.js has ${got}`);
  }
  return problems;
}

// ---- main ----

function main() {
  const css = readFileSync(join(root, 'src/styles/themes.css'), 'utf8');
  const initJs = readFileSync(join(root, 'public/theme-init.js'), 'utf8');
  const ts = readFileSync(join(root, 'src/lib/appearance.svelte.ts'), 'utf8');
  const themes = readThemes(css);
  const failures = [];
  for (const [id, tokens] of Object.entries(themes)) {
    console.log(`\n${id}`);
    for (const p of pairs(tokens)) {
      const ok = p.ratio >= p.min;
      if (p.min > 1) console.log(`  ${ok ? 'ok  ' : 'FAIL'} ${p.ratio.toFixed(2).padStart(5)}:1 (need ${p.min})  ${p.name}`);
      if (!ok) failures.push(`${id}: ${p.name} is ${p.ratio.toFixed(2)}:1, needs ${p.min}:1`);
    }
  }
  const drift = driftProblems(css, initJs, ts);
  if (!themes['field-kit']) failures.push('there is no field-kit theme (the default)');
  failures.push(...drift);
  if (failures.length > 0) {
    console.error(`\n${failures.length} problem(s):`);
    for (const f of failures) console.error(`  - ${f}`);
    process.exit(1);
  }
  console.log(`\ncontrast ok: ${Object.keys(themes).length} themes`);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
