// MANIFEST GUARD. Fails when the permission surface differs from
// permissions.allow.json. Checks the template and, when present, dist/.
// To add a permission you must change the allowlist in the same PR, where a
// reviewer sees it (R7: nobody quietly adds host access).

import { readFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { PLACEHOLDER_ORIGIN, checkManifest } from "./lib.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const allow = JSON.parse(await readFile(path.join(root, "permissions.allow.json"), "utf8"));

let failed = false;
// The template always carries the placeholder; dist carries whatever
// PORTAL_ORIGIN the build was given (placeholder when unset).
for (const [label, file, origin] of [
  ["template", "manifest.template.json", PLACEHOLDER_ORIGIN],
  ["dist", "dist/manifest.json", process.env.PORTAL_ORIGIN ?? PLACEHOLDER_ORIGIN],
]) {
  const p = path.join(root, file);
  if (!existsSync(p)) {
    if (label === "template") throw new Error("manifest.template.json missing");
    console.error("manifest guard (dist): dist/manifest.json missing; run the build first");
    failed = true;
    continue;
  }
  let text = await readFile(p, "utf8");
  if (label === "template") text = text.replaceAll("__PORTAL_ORIGIN__", PLACEHOLDER_ORIGIN);
  for (const x of checkManifest(JSON.parse(text), allow, origin)) {
    failed = true;
    console.error(`manifest guard (${label}): ${x}`);
  }
}
if (failed) {
  console.error("\nIf the change is intended, update extension/permissions.allow.json in the same PR and say why.");
  process.exit(1);
}
console.log("manifest guard: permission surface matches the allowlist");
