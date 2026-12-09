// Build the unpacked extension into dist/. No network, no remote code.
// Portal address: PORTAL_ORIGIN env, else portal.config.json {"portalOrigin"},
// else the placeholder (the extension then says "Portal not connected").

import { build } from "esbuild";
import { cp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { PLACEHOLDER_ORIGIN, validateOrigin } from "./lib.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dist = path.join(root, "dist");

async function portalOrigin() {
  const env = process.env.PORTAL_ORIGIN;
  if (env) return validateOrigin(env);
  const cfg = path.join(root, "portal.config.json");
  if (existsSync(cfg)) {
    const j = JSON.parse(await readFile(cfg, "utf8"));
    if (typeof j.portalOrigin === "string") return validateOrigin(j.portalOrigin);
  }
  return PLACEHOLDER_ORIGIN;
}

const origin = await portalOrigin();
await rm(dist, { recursive: true, force: true });
await mkdir(dist, { recursive: true });

await build({
  entryPoints: {
    background: path.join(root, "src/background.ts"),
    popup: path.join(root, "src/ui/popup.ts"),
    sidepanel: path.join(root, "src/ui/sidepanel.ts"),
    options: path.join(root, "src/ui/options.ts"),
    "github-pr": path.join(root, "src/page/github-pr.ts"),
  },
  outdir: dist,
  bundle: true,
  format: "iife",
  target: "chrome120",
  platform: "browser",
  minify: false, // readable output: the code is the review artifact
  sourcemap: false,
  legalComments: "none",
  logLevel: "warning",
});

await cp(path.join(root, "static"), dist, { recursive: true });
const manifest = (await readFile(path.join(root, "manifest.template.json"), "utf8")).replaceAll("__PORTAL_ORIGIN__", origin);
JSON.parse(manifest); // must stay valid JSON
await writeFile(path.join(dist, "manifest.json"), manifest);
console.log(`built dist/ (Portal origin: ${origin === PLACEHOLDER_ORIGIN ? "placeholder, not connected" : "configured"})`);
