// Tiny static server for dist/ that sends the real CSP as an HTTP header (including
// frame-ancestors, which a <meta> tag cannot carry). Used by `npm run preview` and Playwright.
import { createServer } from "node:http";
import { readFile, stat } from "node:fs/promises";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { cspHeader } from "../csp.mjs";

const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "dist");
const port = Number(process.env.PORT ?? 4173);
const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json",
  ".webmanifest": "application/manifest+json",
  ".png": "image/png",
  ".pdf": "application/pdf",
  ".ttf": "font/ttf",
};

createServer(async (req, res) => {
  const url = new URL(req.url ?? "/", "http://localhost");
  // Served under /trial/ like the real host; anything else redirects there.
  if (!url.pathname.startsWith("/trial/")) {
    res.writeHead(302, { location: "/trial/" }).end();
    return;
  }
  let path = normalize(decodeURIComponent(url.pathname.slice("/trial".length))).replace(/^(\.\.[/\\])+/, "");
  if (path.endsWith("/")) path += "index.html";
  let file = join(dist, path);
  try {
    if (!(await stat(file)).isFile()) throw new Error("not a file");
  } catch {
    file = join(dist, "index.html"); // single-page app fallback
  }
  try {
    const body = await readFile(file);
    res.writeHead(200, {
      "content-type": types[extname(file)] ?? "application/octet-stream",
      "content-security-policy": cspHeader,
      "x-content-type-options": "nosniff",
      "referrer-policy": "no-referrer",
    });
    res.end(body);
  } catch {
    res.writeHead(404).end("not found");
  }
}).listen(port, "127.0.0.1", () => console.log(`serving dist on http://127.0.0.1:${port}`));
