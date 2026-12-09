// Bundle-size report for dist/ (a report, not a gate: D-009 #8). Prints a
// markdown table; CI appends it to the job summary.
import { gzipSync, brotliCompressSync } from 'node:zlib';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { extname, join, relative } from 'node:path';

const dist = new URL('../dist/', import.meta.url).pathname;
const COUNT = new Set(['.js', '.css', '.html']);

function* walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) yield* walk(p);
    else yield p;
  }
}

const kb = (n) => (n / 1024).toFixed(1);
const rows = [];
const total = { raw: 0, gz: 0, br: 0 };
const first = { raw: 0, gz: 0, br: 0 };
for (const file of walk(dist)) {
  if (!COUNT.has(extname(file))) continue;
  const rel = relative(dist, file);
  // the service worker and its runtime are not first-load weight
  const worker = rel === 'sw.js' || rel.startsWith('workbox-');
  const data = readFileSync(file);
  const gz = gzipSync(data, { level: 9 }).length;
  const br = brotliCompressSync(data).length;
  rows.push({ rel, raw: data.length, gz, br, worker });
  for (const t of worker ? [total] : [total, first]) {
    t.raw += data.length;
    t.gz += gz;
    t.br += br;
  }
}
rows.sort((a, b) => b.raw - a.raw);
console.log('| file | raw KB | gzip KB | brotli KB |');
console.log('|---|---:|---:|---:|');
for (const r of rows) {
  console.log(`| ${r.rel}${r.worker ? ' (worker)' : ''} | ${kb(r.raw)} | ${kb(r.gz)} | ${kb(r.br)} |`);
}
console.log(`| **first load (no worker files)** | ${kb(first.raw)} | ${kb(first.gz)} | ${kb(first.br)} |`);
console.log(`| **all** | ${kb(total.raw)} | ${kb(total.gz)} | ${kb(total.br)} |`);
