---
id: flynnos-copy
kind: command
summary: The program that copies FlynnOS records into the private design repo each night, imports that repo once, and pins procedures for workers
spec_hash: 0e9117cd43911266
---

# flynnos-copy

`flynnos-copy` keeps the private design repo in step with FlynnOS. The nightly `copy` writes the records out as files, `import` reads the files in once, `pin` and `plugin-render` hand procedures to workers and to Claude Code, `check-config` looks at the settings first, and `check` says whether a recent good copy exists.

It never opens the store. It talks to FlynnOS through a door: the words after `--` on the command line are a program that speaks to the server (for example `ssh arcade-runner`), so what it may do is what that door's account may do. What it prints is counts and short words, never record text. The settings are the `[copy]` table in `flynnos.toml` (see [flynnos](../settings/flynnos.md)). Run it with no command, or with one it does not know, and it prints its usage and exits 2.

## Commands

### flynnos-copy copy
<!-- gem: cli/flynnos-copy copy | 20df93728e8cb441 -->

Use: `flynnos-copy copy [--allow-local-remote] [--git-program PATH] [--config FILE] [--machine NAME] [--mode verify|write] [--against REV] [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] [--timeout-s N] [--notify-door-json JSON] -- DOOR...`

Writes the files FlynnOS owns in the design repo from the records, then commits and pushes them. It reads the records through the read door, writes them with the mirror's renderers, and checks the result parses back to the same records. Only files FlynnOS owns are touched, nothing is deleted, no link is followed, and nothing is pushed with force. A copy starts with a lock in `state_dir`: another copy running gives exit 75.

`--mode` is `verify` or `write`; the default is the `[copy]` `mode`, which is `verify`. Verify compares and writes nothing. Write commits what changed and pushes it, and accepts only a remote like `git@github.com:<owner>/everything-app.git`. A file someone edited by hand since the last copy is left alone (or the whole run stops, by `on_hand_edit`). `--against REV` verifies against that revision of the clone instead of the remote head, and is refused in write mode. `--report-dir DIR` writes a private report file there, named by `--date`. `--zone-offset` and `--zone-name` set the home time zone for dates, `--timeout-s` how long a door call may take (default 300). `--git-program` and `--allow-local-remote` are for tests. If a run fails and `sea_ticket` is set, `--notify-door-json '["prog","arg"]'` names a door that comments on that ticket.

It prints one line of JSON, format `copy/1`: `mode`, `status` (`ok`, `content_diff`, `hand_edit` or `not_live`), `marker`, `pushed` and `counts`. The same goes into `last.json` in `state_dir`, and a write run that exits 0 is also kept in `last-good.json` there.

| Exit | Meaning |
|---|---|
| 0 | Done. |
| 1 | Failed (door, git, files). |
| 2 | Usage or settings that do not parse. |
| 3 | The records and the repo differ, or the round-trip check failed. Nothing was pushed. |
| 4 | A hand edit was left alone. |
| 5 | The push was refused after every retry. |
| 6 | A file was left out because a record behind it is not live. |
| 7 | A record read came back short, masked, refused or out of step. |
| 75 | Another copy is running. |

Changes: write mode changes the private repo, `last.json` and `last-good.json`; verify mode changes only `last.json`.

```
flynnos-copy copy --config ~/flynnos.toml --mode verify -- ssh arcade-runner
```

### flynnos-copy verify
<!-- gem: cli/flynnos-copy verify | dc3f01073b441416 -->

Use: `flynnos-copy verify [--allow-local-remote] [--git-program PATH] [--config FILE] [--machine NAME] [--against REV] [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] [--timeout-s N] [--notify-door-json JSON] -- DOOR...`

The same as `copy --mode verify`, with the mode fixed: it compares the records with the repo and writes nothing to it. A `--mode` given with it is ignored. Output, options and exit codes are those of `copy`. Run it to see whether tonight's copy would change anything.

Changes: nothing in the repo; it writes `last.json` in `state_dir`.

```
flynnos-copy verify --config ~/flynnos.toml -- ssh arcade-runner
```

### flynnos-copy import
<!-- gem: cli/flynnos-copy import | 6ef71d3b6a2a5c97 -->

Use: `flynnos-copy import --design DIR [--path OWNED_PATH] [--config FILE] [--machine NAME] [--public DIR] [--dry-run] [--state FILE] [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] [--timeout-s N] -- DOOR...`

Reads a checkout of the design repo (`--design DIR`) and writes it into FlynnOS as records, in numbered batches through `plan` and `apply`. `--public DIR` adds the public repo's checkout, the source of the F decisions. `--path OWNED_PATH` brings in only that one file, for a hand edit; any other path is refused with exit 2.

Run it first with `--dry-run`. It sends nothing, asks the server to check the plan, and writes a report file named `<date>-report.md` to `--report-dir` (default `docs/import` in the checkout). A real import needs `--state FILE`, where it keeps what it has done so a rerun does not repeat it. It uses the `[copy]` settings only for its lock: an import and a copy never run together. `--zone-offset` and `--zone-name` set the time zone for dates, `--timeout-s` the door timeout (default 300).

It prints one line of JSON, format `import/1`, with totals (new, same, updated, conflicts, warnings), the number of rules, blockers and plan problems, and for a real import `ops_sent` and `batches`. Exit 0 done, 1 any other failure, 2 usage, 3 blockers: with blockers a real import applies nothing, so read the report from a dry run.

Changes: a real import writes records into FlynnOS and the state file; `--dry-run` writes only the report file.

```
flynnos-copy import --design ~/design --dry-run -- ssh arcade-runner
```

### flynnos-copy check
<!-- gem: cli/flynnos-copy check | c3e4697eb9d8f731 -->

Use: `flynnos-copy check [--config FILE] [--machine NAME] [--max-age-h N]`

Says whether the copy is still working, from the records in `state_dir`: `last.json` (the latest run) and `last-good.json` (the latest write run that exited 0). It prints `{"schema":"copy-check/1","ok":...,"age_hours":...,"problems":[...]}`. The problems are `no_good_copy`, `good_copy_stale` (older than `--max-age-h`, default 36), `good_copy_in_future` (its time is more than an hour ahead of the clock), `last_run_failed` (the latest run was a write run that did not end `ok`) and `last_run_unreadable`. It opens no door and makes no network call. Nothing runs it on its own.

Exit 0 when there is no problem, 1 when there is one, 2 for usage or settings that do not parse.

Changes: nothing.

```
flynnos-copy check --config ~/flynnos.toml
```

### flynnos-copy check-config
<!-- gem: cli/flynnos-copy check-config | f28192a0c1abdd28 -->

Use: `flynnos-copy check-config [--config FILE] [--machine NAME] [--parse-only]`

Checks the `[copy]` settings, and what they point to, before a run. It reads no key, opens no door and makes no network call. It prints `{"schema":"copy-config/1","ok":...,"mode":...,"problems":[...]}`, where each problem is a code and never a path or value:

| Problem | What to do |
|---|---|
| `remote_not_github` | In write mode the remote must be `git@github.com:<owner>/everything-app.git`. |
| `no_deploy_key`, `deploy_key_missing` | Set `deploy_key_path` to a plain file that exists. |
| `deploy_key_mode` | Make the key file readable by its owner only. |
| `no_known_hosts`, `known_hosts_missing` | Set `known_hosts_path` to a plain file that exists. |
| `known_hosts_writable` | The file must not be writable by group or others. |
| `known_hosts_fingerprint` | It must hold exactly one `github.com ssh-ed25519` line with GitHub's published key. |
| `state_dir_missing` | Make the folder `state_dir` names. |
| `git_missing` | `/usr/bin/git` is not there; git is not a setting. |

`--parse-only` checks only that the settings parse and prints `ok` true. `--machine NAME` lays `[machine.NAME.copy]` over `[copy]`. With no `--config` the defaults are checked. Exit 0 ready, 1 a problem was found, 2 the settings do not parse.

Changes: nothing, it only looks.

```
flynnos-copy check-config --config ~/flynnos.toml
```

### flynnos-copy pin
<!-- gem: cli/flynnos-copy pin | 0b6169bfc710c573 -->

Use: `flynnos-copy pin DIR [--name NAME]... -- DOOR...`

Puts the listed procedures into a worker's clone `DIR`, so a headless worker (`claude -p`, the Agent SDK, a CI job) can use them: those get no skills from an MCP server. It reads each procedure through the door (`get @skill`, `get @skill/<name>`), checks every file the way the server does (UTF-8 text, no hidden characters, sha256 and size, `SKILL.md` against the name) and works the manifest digest out again. Only if all of that passes does it write:

- `DIR/.claude/skills/<name>/...`: the files.
- `DIR/.claude/skills/flynnos-pin.json` (format `procedure-pin/1`): each procedure's name, version, `PRC-n`, digest, focus and manifest.

Without `--name` it pins every procedure with a `flynnos-catalogue` line, and removes a folder its last pin wrote that is not pinned now. With `--name NAME` (repeat it) it pins just those and keeps the others. A folder is replaced only when the last pin wrote it and it still holds exactly what that pin wrote; any other folder of that name is refused, and no link is followed. After writing it checks the copy against the server. `--timeout-s` sets the door timeout (default 120).

It prints `{"pinned":[{name,version,digest}]}`. Exit 0 done, 1 refused (nothing new written), 2 usage.

Changes: writes files under `DIR/.claude/skills`.

```
flynnos-copy pin ~/work/clone --name work-ticket -- ssh arcade-runner
```

### flynnos-copy pin-verify
<!-- gem: cli/flynnos-copy pin-verify | a904441a9c69ade3 -->

Use: `flynnos-copy pin-verify DIR [--expect NAME=DIGEST]... [-- DOOR...]`

Checks a worker clone's pinned procedures before the worker starts. A clone that agrees with itself proves nothing, so it also needs something from outside, and refuses to run without one:

- `--expect name=sha256:<hex>` (repeat it, or set `FLYNNOS_PIN_EXPECT="name=digest,name=digest"`): exactly these procedures at exactly these digests.
- A door after `--`: each pinned digest must be one the owner confirmed.

Then it checks that the pin file is `procedure-pin/1` and pins at least one procedure; that `.claude`, the skills folder, the pin file and every pinned file are real files, not links; that every file has its sha256 and size and passes the server's file checks; that each digest is what its manifest gives; that no unlisted file is in a pinned folder; and that no other skill folder is in `.claude/skills`.

It prints `{"verified":[{name,version,digest}]}` and exits 0, or prints every problem on stderr and exits 1 (2 usage).

Changes: nothing, it only looks.

```
flynnos-copy pin-verify ~/work/clone --expect work-ticket=sha256:<hex> && claude -p "work FT-12"
```

### flynnos-copy plugin-render
<!-- gem: cli/flynnos-copy plugin-render | 721005ea15646639 -->

Use: `flynnos-copy plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]... -- DOOR...`

Turns the procedures the owner confirmed into a Claude Code plugin folder `--out DIR`, so skills and the FlynnOS connector can reach chat on desktop, web and phone. It writes `.claude-plugin/plugin.json` (with a version that changes exactly when the content does), `.mcp.json` (the connector, at the `[copy]` `plugin_connector_url`, which has no default: with it unset the render is refused), `skills/<name>/...` byte for byte, `README.md`, and `flynnos-render.json` (format `plugin-render/1`, each procedure's name, version, `PRC-n`, digest, and the tree digest). `--config FILE` is required.

It renders every procedure in the `desk` catalogue, or only those named with `--name` (a runbook may be named). Only a live, current version the owner confirmed is rendered: others are listed as skipped, or refused if named. One bad procedure refuses the whole render: a bad file, a digest that does not match, a `SKILL.md` that fails `skill-check`, or one that sets `allowed-tools`. Paths are checked twice (letters, digits and `. _ -`, no `.` or `..`, nothing starting `.git`), and nothing is written outside `DIR`. `DIR` must be empty (a `.git` is left alone) or hold exactly what the last render wrote; anything else is refused with nothing deleted. The same input gives the same folder.

It prints `{"rendered":[...],"skipped":[{name,reason}],"tree_digest":...,"version":...}`. Exit 0 done, 1 refused, 2 usage. Each render reads every procedure through `get @skill/<name>`, so it counts as a load in the skill stats. It does not push anything: pushing to the private repo is not built.

Changes: writes files under `DIR`.

```
flynnos-copy plugin-render --out ~/plugin-out --config ~/flynnos.toml -- ssh arcade-runner
```

## See also

- [flynnos](../settings/flynnos.md): the `[copy]` settings
- [skill](../registry/skill.md): the procedures that `pin` and `plugin-render` read
- [get](../mcp-tool/get.md): the tool the door's reads go through
