---
id: flynnos-copy plugin-render
kind: cli
summary: flynnos-copy plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]... -- DOOR...
spec_hash: 721005ea15646639
---

# flynnos-copy plugin-render

`flynnos-copy plugin-render` turns the procedures the owner confirmed into a Claude Code plugin folder, so the skills and the FlynnOS connector can reach chat on desktop, web and phone from one private plugin repo (FT-173). It reads each procedure through the normal door (`get @skill`, `get @skill/<name>`, every file by `resources/read`), as `flynnos-copy pin` does, and writes into `DIR`:

- `.claude-plugin/plugin.json`: name, description and a version that changes exactly when the rendered content does;
- `.mcp.json`: the connector entry, an HTTP server whose URL is the `[copy] plugin_connector_url` setting (see `flynnos.copy`). The URL is configuration, never code: with it unset the render is refused;
- `skills/<name>/<path>`: each procedure's files, byte for byte;
- `README.md`: says the folder is generated;
- `flynnos-render.json` (format `plugin-render/1`): each procedure's name, version, `PRC-n`, digest and manifest, and the tree digest.

```sh
flynnos-copy plugin-render --out ~/plugin-out --config ~/flynnos.toml -- ssh arcade-runner
flynnos-copy plugin-render --out ~/plugin-out --config ~/flynnos.toml --name nightly-runbook -- ssh arcade-runner
```

What is rendered: every procedure `get @skill` lists that is in the `desk` catalogue, or exactly the ones named with `--name` (a runbook may be named). Only a version that is live, current and confirmed by the owner is rendered; a proposed, retired or unconfirmed one is skipped (listed) or, if named, refused. Before anything is written every file is checked against its sha256 and size, the manifest digest is worked out again, and each skill passes the same `skill-check` rules CI applies to the repo's own skills. One bad procedure refuses the whole render and nothing new is written.

Paths come from records, so they are checked twice: relative, letters, digits and `. _ -`, no `.` or `..` part, no part starting `.git`. Nothing is written outside `DIR`, and no link is followed. `DIR` must be empty (a `.git` is left alone) or hold exactly what the last render wrote: `flynnos-render.json` (format `plugin-render/1`) lists every file with its sha256, and the files under `.claude-plugin`, `.mcp.json`, `README.md` and `skills` must be those, with none added, changed or missing. Anything else (a folder with only a `README.md`, a hand-added file under `skills/`, a render interrupted half way) is refused with nothing deleted: move it away or empty the folder. The same input gives the same folder, byte for byte, sorted, with no date in it.

A procedure whose `SKILL.md` sets `allowed-tools` (it pre-approves tools for Claude) is refused: the command exits 1 with an error naming each such procedure and why, before anything is deleted or written, so no partial folder is left. A `SKILL.md` whose front matter cannot be read (for example capitals in a key, or every line indented) is refused the same way. Remove the field and confirm a new version of the procedure to render it. If a hand edit lands in `DIR` while a render is being built, the folder is checked again just before the first delete and the render is refused with nothing deleted.

It prints `{"rendered":[{name,version,digest}],"skipped":[{name,reason}],"tree_digest":...,"version":...}`. Exit 0 done, 1 refused, 2 usage.

Each render reads every rendered procedure through `get @skill/<name>`, so each render counts as a load in the skill stats (`get @skill` shows loads per digest, FT-177); a scheduled render adds one load per procedure per run.

This is the render only. Pushing the folder to the private repo needs a GitHub write token that Flynn creates (FT-215); that step is not built, and no token is handled here (RL-51).
