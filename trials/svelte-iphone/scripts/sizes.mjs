// Reports first-load JS (and CSS) sizes, raw / gzip / brotli, from dist/index.html:
// the entry script plus every modulepreload link. Lazy chunks are listed separately.
// Prints Markdown; CI appends it to the job summary.
import { readFileSync, readdirSync } from "node:fs";
import { brotliCompressSync, gzipSync, constants } from "node:zlib";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "dist");
const html = readFileSync(join(dist, "index.html"), "utf8");

const refs = (re) => [...html.matchAll(re)].map((m) => m[1].replace(/^(\.\/|\/trial\/)/, ""));
const firstJs = [
  ...new Set([
    ...refs(/<script[^>]*type="module"[^>]*src="([^"]+)"/g),
    ...refs(/<link[^>]*rel="modulepreload"[^>]*href="([^"]+)"/g),
  ]),
];
const firstCss = refs(/<link[^>]*rel="stylesheet"[^>]*href="([^"]+)"/g);

const measure = (rel) => {
  const buf = readFileSync(join(dist, rel));
  return {
    rel,
    raw: buf.length,
    gzip: gzipSync(buf, { level: 9 }).length,
    brotli: brotliCompressSync(buf, {
      params: { [constants.BROTLI_PARAM_QUALITY]: 11 },
    }).length,
  };
};
const kb = (n) => (n / 1024).toFixed(1);
const table = (title, rows) => {
  const sum = rows.reduce((a, r) => ({ raw: a.raw + r.raw, gzip: a.gzip + r.gzip, brotli: a.brotli + r.brotli }), {
    raw: 0, gzip: 0, brotli: 0,
  });
  let out = `### ${title}\n\n| file | raw KB | gzip KB | brotli KB |\n|---|---:|---:|---:|\n`;
  for (const r of rows) out += `| ${r.rel} | ${kb(r.raw)} | ${kb(r.gzip)} | ${kb(r.brotli)} |\n`;
  out += `| **total** | **${kb(sum.raw)}** | **${kb(sum.gzip)}** | **${kb(sum.brotli)}** |\n\n`;
  return out;
};

const assets = readdirSync(join(dist, "assets")).map((f) => `assets/${f}`);
const lazy = assets.filter((f) => /\.m?js$/.test(f) &&!firstJs.includes(f));

let md = "## Svelte trial bundle sizes\n\n";
md += table("First-load JavaScript", firstJs.map(measure));
md += table("First-load CSS", firstCss.map(measure));
md += table("Lazy JavaScript (loaded on demand)", lazy.map(measure));
process.stdout.write(md);
