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
const allowRaw = JSON.parse(await readFile(path.join(root, "permissions.allow.json"), "utf8"));
const allow = { ...allowRaw };
// The one host permission is the Portal origin, a build-time value. Allow
// exactly one https origin pattern in its place, never a wildcard host.
const portalPattern = `${process.env.PORTAL_ORIGIN ?? PLACEHOLDER_ORIGIN}/*`;

let failed = false;
for (const [label, file, replace] of [
  ["template", "manifest.template.json", true],
  ["dist", "dist/manifest.json", false],
]) {
  const p = path.join(root, file);
  if (!existsSync(p)) {
    if (label === "template") throw new Error("manifest.template.json missing");
    continue;
  }
  let text = await readFile(p, "utf8");
  if (replace) text = text.replaceAll("__PORTAL_ORIGIN__", PLACEHOLDER_ORIGIN);
  const manifest = JSON.parse(text);
  const expect = { ...allow };
  expect.host_permissions = (allow.host_permissions ?? []).map((h) => (h === "PORTAL" ? portalPattern : h));
  const problems = checkManifest(manifest, expect);
  for (const x of problems) {
    failed = true;
    console.error(`manifest guard (${label}): ${x}`);
  }
}
if (failed) {
  console.error("\nIf the change is intended, update extension/permissions.allow.json in the same PR and say why.");
  process.exit(1);
}
console.log("manifest guard: permission surface matches the allowlist");
