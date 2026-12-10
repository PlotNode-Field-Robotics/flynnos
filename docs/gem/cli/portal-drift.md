---
id: portal-drift
kind: cli
summary: portal-drift [--root DIR] [--strict]
spec_hash: cb7e1cd3937ebcd4
---

# portal-drift

`portal-drift` says where the Portal's data-driven views have drifted apart. The Views screen is built from three things that live in different places and are read by different code: the registry data (`crates/flynnosd/data/registry.json`), the web page (`web/src`) and the design tokens (CSS custom properties). Each can be edited on its own and still pass its own tests; this reads them together.

```sh
portal-drift                  # every check, from the repo root
portal-drift --strict         # a check with nothing to read yet also fails
portal-drift --root /path/to/checkout
```

It prints `ok`, `SKIP` or `FAIL` per check and exits 1 on any `FAIL`, 2 on a usage error (or when a file cannot be written, see `portal-drift schema`). CI runs it as a test (`tools/portal-drift/tests/repo.rs`) inside the `test` job of `ci`, so it needs no job of its own.

What it checks:

- **The registry data matches a generated JSON Schema.** The schema is built from the daemon's own constants (the layouts and accents the registry builder allows), so the two cannot disagree. A misspelt key is a failure: the daemon ignores keys it does not know, so a typo such as `acent` would otherwise do nothing, silently. The committed copy (`crates/flynnosd/data/registry.schema.json`, for editors) must equal the generated one; `portal-drift schema --write` refreshes it.
- **Views name real columns.** Every column a view shows exists, a sort is on a column that allows sorting, a filter on a column that allows filtering, a view's layout is one the data lists, a kind's `default_view` is one of its views, and `item_path` holds `{id}`.
- **The page and the daemon draw the same layouts.** `DRAWN_LAYOUTS` in `web/src/lib/registry.ts` equals the daemon's `LAYOUTS`, and the data lists none the page cannot draw.
- **The page shows every column.** Each column in the data has a `case` in the page's `cellText`; otherwise its cells would be blank.
- **Design tokens are defined.** Each accent the daemon allows (other than `plain`) has a token of that name, and every `var(--x)` without a fallback in `web/src` names a property that some token file, style or script declares.
- **Theme blocks define the same tokens, when themes exist.** Each `[data-theme]` block must define exactly the properties the default `:root` block does, and the check counts the blocks it compared. With no theme block to compare (a tree with one token file) it reports `SKIP`, and `--strict` fails on that, so a theme check that compared nothing is never shown as a pass.
- **Every field type has a cell, a display and an editor renderer**, and **every override is registered.** Both read `web/src/lib/renderers.json` (field types to three files under `web/src`; overrides with a seam of `field`, `template` or `layout`, the keys that seam needs, and an existing file; every file under `web/src/overrides/` must be listed). Until that manifest exists these two report `SKIP` with the reason; they never report a pass for something that is not there.

It reads files only. It never starts the app and uses no sample data.

Not built yet: the `/_catalog` page (every field type and layout drawn from fixtures) and its report-only screenshots, and a check that the registry's kinds exist (the daemon's own test builds the registry from the real plugin set, which covers that).

Why: stage 5 makes kinds, views and looks data, edited without touching the app (F-056.5, RL-30). That only stays safe if a bad edit fails the pull request instead of showing up on a phone.
