# Dependency budget

Install with `npm ci --ignore-scripts`. Every package is a dev dependency: the
built extension contains only our own code (no runtime dependencies, no
remote code). Anything new needs a line here, a reason, and a lockfile change.

| Package | Why | Ships in the extension? |
|---|---|---|
| `typescript` | type-check (`tsc --noEmit`) | no |
| `esbuild` | bundle each entry into one plain script, readable (not minified) | no |
| `vitest` | unit tests, run on GitHub only | no |
| `eslint`, `@eslint/js`, `typescript-eslint` | lint, including rules that ban `eval`, `innerHTML` and friends | no |
| `@types/chrome` | types for the `chrome.*` APIs | no (types only) |

Not used, on purpose: Vite (esbuild alone is enough), Svelte (the side panel is
plain TypeScript with `textContent`; revisit when the Portal's components are
shareable), any UI or state library, any polyfill.

Checks: `npm audit` is clean at the time of writing. Versions are kept current
by Dependabot once an npm entry for `/extension` is added to
`.github/dependabot.yml` (a shared file, left to the coordinator).
