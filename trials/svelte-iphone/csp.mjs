// The one source of truth for the trial's Content-Security-Policy.
// Used by vite.config.ts (the <meta> tag) and scripts/serve.mjs (the real header).
//
// Deviation from the Portal's strict baseline, with its reason:
//   manifest-src 'self'  default-src 'none' also blocks the web app manifest
//                        fetch, and without a manifest there is no standalone
//                        Home Screen install. Nothing else is loosened.
// Not added on purpose: 'unsafe-inline', 'unsafe-eval', 'wasm-unsafe-eval'.
//   PDF.js runs as a same-origin module worker (worker-src 'self'; blob: is
//   allowed because the baseline allows it and PDF.js may fall back to it),
//   renders to canvas, and is started with useWasm:false so no WebAssembly
//   compile is needed. The synthetic PDF has no JPEG2000/JBIG2 images, the only
//   thing that would want wasm.
export const CSP_DIRECTIVES = [
  ["default-src", "'none'"],
  ["script-src", "'self'"],
  ["style-src", "'self'"],
  ["connect-src", "'self'"],
  ["img-src", "'self' data: blob:"],
  ["worker-src", "'self' blob:"],
  ["manifest-src", "'self'"],
  ["base-uri", "'none'"],
  ["form-action", "'none'"],
  ["frame-ancestors", "'none'"],
];

/** Full policy for an HTTP header. */
export const cspHeader = CSP_DIRECTIVES.map(([k, v]) => `${k} ${v}`).join("; ");

/** Policy for a <meta> tag: frame-ancestors is ignored there, so it is left out. */
export const cspMeta = CSP_DIRECTIVES.filter(([k]) => k !== "frame-ancestors")
  .map(([k, v]) => `${k} ${v}`)
  .join("; ");
