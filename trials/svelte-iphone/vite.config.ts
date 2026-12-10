import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { defineConfig, type Plugin } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { cspMeta } from "./csp.mjs";

const require = createRequire(import.meta.url);

/** Emit the CSP as a <meta> tag (first thing in <head>). The real header comes from the host (README). */
function csp(): Plugin {
  return {
    name: "trial-csp",
    apply: "build",
    transformIndexHtml: {
      order: "post",
      handler: () => [
        {
          tag: "meta",
          attrs: { "http-equiv": "Content-Security-Policy", content: cspMeta },
          injectTo: "head-prepend",
        },
      ],
    },
  };
}

/** Ship only the two standard PDF fonts the synthetic sample uses (Helvetica maps to Liberation Sans). */
function pdfFonts(): Plugin {
  const dir = join(dirname(require.resolve("pdfjs-dist/package.json")), "standard_fonts");
  const files = ["LiberationSans-Regular.ttf", "LiberationSans-Bold.ttf"];
  return {
    name: "trial-pdf-fonts",
    apply: "build",
    generateBundle() {
      for (const f of files) {
        this.emitFile({ type: "asset", fileName: `pdf-fonts/${f}`, source: readFileSync(join(dir, f)) });
      }
    },
  };
}

export default defineConfig({
  base: "/trial/", // served by the host under /trial/, same origin as the future Portal
  plugins: [svelte(), csp(), pdfFonts()],
  build: {
    target: "es2022",
    cssCodeSplit: true,
    assetsInlineLimit: 0, // inlined assets become data: URLs; keep every file a real file
    modulePreload: { polyfill: false },
  },
});
