// Privacy check over the BUILT output (dist/): no addresses, emails, tokens,
// keys, or hosts beyond the allowlist. Prints file names only, never matches.

import { readdir, readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { scanText } from "./lib.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dist = path.join(root, "dist");

async function* walk(dir) {
  for (const e of await readdir(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else yield p;
  }
}

const problems = [];
let n = 0;
for await (const f of walk(dist)) {
  n++;
  problems.push(...scanText(path.relative(dist, f), await readFile(f, "utf8")));
}
if (n === 0) {
  console.error("privacy check: dist/ is empty; run the build first");
  process.exit(1);
}
if (problems.length) {
  for (const p of problems) console.error(`privacy check: ${p}`);
  process.exit(1);
}
console.log(`privacy check: ${n} files clean`);
