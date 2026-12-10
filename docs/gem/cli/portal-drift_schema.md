---
id: portal-drift schema
kind: cli
summary: portal-drift schema [--write] [--root DIR]
spec_hash: c1a3635c823dc68c
---

# portal-drift schema

`portal-drift schema` prints the JSON Schema of the registry data file (`crates/flynnosd/data/registry.json`). With `--write` it saves it as `crates/flynnosd/data/registry.schema.json` instead, which editors can use to check and complete the data while it is edited.

```sh
portal-drift schema            # print
portal-drift schema --write    # refresh the committed copy
```

If `--write` cannot save the file (for example `--root` is not a checkout), it prints the reason and exits 2; a usage error also exits 2.

The schema is generated from code, never hand-edited: the lists of layouts and accents in it are the daemon's own constants, and the other lists (column types) are the ones the page can show. `portal-drift` fails when the committed copy is stale, so adding a layout or an accent in the daemon means running this once and committing the result.

Why: the data file is the one place a new kind, view or look is added (RL-30), so it needs a written-down shape that CI holds it to (FT-277).
