---
id: flynnos-pin
kind: command
summary: The program that writes the procedures the owner confirmed to disk: pinned into a worker's clone, or as a Claude Code plugin
spec_hash: 6618ceab5d33524b
---

# flynnos-pin

`flynnos-pin` hands the procedures the owner confirmed to programs that cannot fetch them from FlynnOS. `pin` writes them into a worker's clone, `pin-verify` checks that copy before the worker starts, and `plugin-render` builds the FlynnOS plugin for Claude Code.

It never opens the store. It talks to FlynnOS through a door: the words after `--` on the command line are a program that speaks to the server (for example `ssh arcade-runner`), so what it may do is what that door's account may do. Its one setting is in the `[plugin]` table in `flynnos.toml` (see [flynnos](../settings/flynnos.md)). It is not part of the ARCADE build: run it from the code folder with `cargo run -p flynnos-pin --`. With no command, or with one it does not know, it prints its usage and exits 2.

## Commands

### flynnos-pin pin
<!-- gem: cli/flynnos-pin pin | 2b33a1827e67b1aa -->

Use: `flynnos-pin pin DIR [--name NAME]... -- DOOR...`

Puts the listed procedures into a worker's clone `DIR`, so a headless worker (`claude -p`, the Agent SDK, a CI job) can use them: those get no skills from an MCP server. It reads each procedure through the door (`get @skill`, `get @skill/<name>`), checks every file the way the server does (UTF-8 text, no hidden characters, sha256 and size, `SKILL.md` against the name) and works the manifest digest out again. Only if all of that passes does it write:

- `DIR/.claude/skills/<name>/...`: the files.
- `DIR/.claude/skills/flynnos-pin.json` (format `procedure-pin/1`): each procedure's name, version, `PRC-n`, digest, focus and manifest.

Without `--name` it pins every procedure with a `flynnos-catalogue` line, and removes a folder its last pin wrote that is not pinned now. With `--name NAME` (repeat it) it pins just those and keeps the others. A folder is replaced only when the last pin wrote it and it still holds exactly what that pin wrote; any other folder of that name is refused, and no link is followed. After writing it checks the copy against the server. `--timeout-s` sets the door timeout (default 120).

It prints `{"pinned":[{name,version,digest}]}`. Exit 0 done, 1 refused (nothing new written), 2 usage.

Changes: writes files under `DIR/.claude/skills`.

```
flynnos-pin pin ~/work/clone --name work-ticket -- ssh arcade-runner
```

### flynnos-pin pin-verify
<!-- gem: cli/flynnos-pin pin-verify | 69b5268327a9f4cc -->

Use: `flynnos-pin pin-verify DIR [--expect NAME=DIGEST]... [-- DOOR...]`

Checks a worker clone's pinned procedures before the worker starts. A clone that agrees with itself proves nothing, so it also needs something from outside, and refuses to run without one:

- `--expect name=sha256:<hex>` (repeat it, or set `FLYNNOS_PIN_EXPECT="name=digest,name=digest"`): exactly these procedures at exactly these digests.
- A door after `--`: each pinned digest must be one the owner confirmed.

Then it checks that the pin file is `procedure-pin/1` and pins at least one procedure; that `.claude`, the skills folder, the pin file and every pinned file are real files, not links; that every file has its sha256 and size and passes the server's file checks; that each digest is what its manifest gives; that no unlisted file is in a pinned folder; and that no other skill folder is in `.claude/skills`.

It prints `{"verified":[{name,version,digest}]}` and exits 0, or prints every problem on stderr and exits 1 (2 usage).

Changes: nothing, it only looks.

```
flynnos-pin pin-verify ~/work/clone --expect work-ticket=sha256:<hex> && claude -p "work FT-12"
```

### flynnos-pin plugin-render
<!-- gem: cli/flynnos-pin plugin-render | c3270318613a9776 -->

Use: `flynnos-pin plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]... -- DOOR...`

Turns the procedures the owner confirmed into a Claude Code plugin folder `--out DIR`, so skills and the FlynnOS connector can reach chat on desktop, web and phone. It writes `.claude-plugin/plugin.json` (with a version that changes exactly when the content does), `.mcp.json` (the connector, at the `[plugin]` `plugin_connector_url`, which has no default: with it unset the render is refused), `skills/<name>/...` byte for byte, `README.md`, and `flynnos-render.json` (format `plugin-render/1`, each procedure's name, version, `PRC-n`, digest, and the tree digest). `--config FILE` is required.

It renders every procedure in the `desk` catalogue, or only those named with `--name` (a runbook may be named). Only a live, current version the owner confirmed is rendered: others are listed as skipped, or refused if named. One bad procedure refuses the whole render: a bad file, a digest that does not match, a `SKILL.md` that fails `skill-check`, or one that sets `allowed-tools`. Paths are checked twice (letters, digits and `. _ -`, no `.` or `..`, nothing starting `.git`), and nothing is written outside `DIR`. `DIR` must be empty (a `.git` is left alone) or hold exactly what the last render wrote; anything else is refused with nothing deleted. The same input gives the same folder.

It prints `{"rendered":[...],"skipped":[{name,reason}],"tree_digest":...,"version":...}`. Exit 0 done, 1 refused, 2 usage. Each render reads every procedure through `get @skill/<name>`, so it counts as a load in the skill stats. It does not push anything: pushing to the private repo is not built.

Changes: writes files under `DIR`.

```
flynnos-pin plugin-render --out ~/plugin-out --config ~/flynnos.toml -- ssh arcade-runner
```

## See also

- [flynnos](../settings/flynnos.md): the `[plugin]` settings
- [skill](../registry/skill.md): the procedures that `pin` and `plugin-render` read
- [get](../mcp-tool/get.md): the tool the door's reads go through
