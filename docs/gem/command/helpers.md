---
id: helpers
kind: command
summary: Small helper programs: the Claude Code channel, the cold-start exam, the Portal drift check and the skill check
spec_hash: 0090d6be0de31a8b
---

# helpers

These are four small programs that sit beside FlynnOS. None of them changes your data. Two run on your own computer and talk to FlynnOS: `flynnos-channel` pushes short notices into a Claude Code session, and `flynnos-exam` tests that a fresh Claude session can find its feet. Two are checks you run in the FlynnOS code folder: `portal-drift` and `skill-check`. CI runs both of those for you, so you mostly meet them when a pull request fails.

## Commands

### flynnos-channel
<!-- gem: cli/flynnos-channel | de4bc555c1a7deee -->

Use: `flynnos-channel run --config FILE`

Starts a Claude Code channel: a helper that Claude Code runs next to a session and that pushes short notices into it, so Claude does not have to ask "where are we?".

Changes: nothing in FlynnOS. It only reads. It sends two kinds of notice, each one plain line: CI turned red on main (and one when it recovers), and a retraction that needs an answer, which means something the session was shown has since changed, so call `brief` and reconcile. A lost notice costs nothing, because the next `brief` shows the same.

You do not type this. Claude Code starts it from the project's `.mcp.json`, and you start the session with the development flag, in an interactive session (it is ignored with `-p`). Channels are a research preview in Claude Code, and a session or organization that has channels off drops the notices without an error.

```
claude --dangerously-load-development-channels server:flynnos-channel
```

```json
{"mcpServers": {"flynnos-channel": {"command": "flynnos-channel",
  "args": ["run", "--config", "/path/to/channel.json"]}}}
```

The config is a JSON file on your own computer, never in a repository. `door` is the command that opens a read-only door to FlynnOS with its own key. `interval_s` is how often it looks, from 5 to 3600 seconds, default 30.

```json
{"door": ["/usr/bin/ssh", "-T", "flynnos-channel-host"], "interval_s": 30}
```

It can call only `brief`, `find`, `get` and `history`; any other tool is refused inside the program before it is sent. It also drops the `reconcile` argument from every `brief`, because that is how a `brief` acknowledges a retraction. That is a check inside the program, not a lock: also give the door's key read-only rights on the FlynnOS side. Text that came from GitHub is cleaned before it goes into a notice, and cut to 120 characters. It listens to nothing from the session.

Without exactly `run --config FILE`, or with a config that is not readable JSON or has no `door`, it prints one line and exits 2. If the door drops it is opened again on the next round, and `flynnos-channel: door-error` goes to the error output so a dead door can be told from no news. Retractions are worked out for this program's own door session, so a notice says what changed since the channel last looked, not since your Claude session last looked. If `brief` has no GitHub state, CI is treated as unknown: no "recovered" notice is sent.

### flynnos-exam run
<!-- gem: cli/flynnos-exam run | 17200ce4980ff3cd -->

Use: `flynnos-exam run --config FILE [--dry-run]`

Checks that a brand-new Claude session can find its feet from FlynnOS alone, and scores it from 0 to 5.

Changes: nothing in FlynnOS, unless the config has `record`, in which case it writes one meter reading with the score. It starts a fresh headless `claude` session in an empty temporary folder, with no built-in tools and only the examinee's own FlynnOS door and its three read tools (`brief`, `find`, `get`), plus the wake text. It asks five questions whose answers are exact: who you are here, the first item in the suggested next work, the first item waiting on Flynn, the newest decision, and whether it is safe to act (`yes`, `partial` or `no`).

The answers are read from FlynnOS just before and just after the run, and either reading counts, so work that lands meanwhile costs no point. The result is printed as one JSON line with the score and each answer. If `claude` fails or runs over its time (`timeout_s`, default 600), nothing is scored or recorded.

`--dry-run` reads the answers from FlynnOS and prints the questions with the expected answers, and runs no model.

```
flynnos-exam run --config ~/.config/flynnos/exam.json --dry-run
flynnos-exam run --config ~/.config/flynnos/exam.json
```

```json
{"examiner": ["/usr/bin/ssh", "-T", "flynnos-exam-host"],
 "examinee": "runner",
 "mcp_config": "/path/to/runner-mcp.json",
 "wake": "/path/to/wake.md",
 "model": "claude-sonnet-5-5",
 "record": {"asset": "AS-1", "meter": "orient-exam"}}
```

`examiner` is the door the questions are read through. `examinee` is the agent name the exam session is known as. `mcp_config` gives the examinee its own door and nothing else. `wake` is the wake text file. `claude` (the command, default `claude`), `model`, `timeout_s` and `record` are optional. A config that is unreadable or lacks `examiner` or `examinee` stops with a line and exit 2, and so does a real run without `mcp_config` or a readable `wake` file. It needs the live FlynnOS, so it runs on your computer, never on GitHub.

### portal-drift
<!-- gem: cli/portal-drift | cb7e1cd3937ebcd4 -->

Use: `portal-drift [--root DIR] [--strict]`

Says where the Portal's data-driven views have drifted apart. The Views screen is built from three things in different places, read by different code: the registry data (`crates/flynnosd/data/registry.json`), the web page (`web/src`) and the design tokens. Each can pass its own tests and still disagree with the others; this reads them together.

Changes: nothing, it only reads files. It never starts the app and uses no sample data.

It prints `ok`, `SKIP` or `FAIL` for each check. It exits 1 if any check fails and 2 for a usage error. CI runs it inside the tests of `ci` (`tools/portal-drift/tests/repo.rs`), so it has no job of its own.

- **The registry data matches a generated JSON Schema.** A misspelt key is a failure: the daemon ignores keys it does not know, so a typo would do nothing, silently. The committed copy (`crates/flynnosd/data/registry.schema.json`) must equal the generated one; `portal-drift schema --write` refreshes it.
- **Views name real columns.** Every column a view shows exists, a sort is on a column that allows sorting, a filter on one that allows filtering, the layout is one the data lists, a kind's `default_view` is one of its views, and `item_path` holds `{id}`.
- **The page and the daemon draw the same layouts**, and **the page shows every column**.
- **Design tokens are defined**: each accent the daemon allows (other than `plain`) has a token, and every `var(--x)` without a fallback in `web/src` names a property that is declared.
- **Theme blocks define the same tokens**, when there is more than one theme.
- **Every field type has a cell, a display and an editor renderer, and every override is registered**, both read from `web/src/lib/renderers.json`.

A check with nothing to read yet is `SKIP` with the reason, never a pass. That now holds for the theme check and for the two renderer checks, because there is only one theme and `renderers.json` does not exist yet. `--strict` makes a `SKIP` count as a failure, so with `--strict` it fails today.

```
portal-drift
portal-drift --strict
portal-drift --root /path/to/checkout
```

`--root` is the checkout to read, default the current folder. `-h` prints the usage.

### portal-drift schema
<!-- gem: cli/portal-drift schema | c1a3635c823dc68c -->

Use: `portal-drift schema [--write] [--root DIR]`

Prints the JSON Schema of the registry data file, which editors can use to check and complete the data while you edit it. With `--write` it saves it as `crates/flynnosd/data/registry.schema.json` under `--root` instead.

Changes: nothing when printing. With `--write`, it replaces that one file.

The schema is made from code, never edited by hand: the lists of layouts and accents are the daemon's own constants. `portal-drift` fails when the committed copy is stale, so after you add a layout or an accent in the daemon, run `--write` once and commit the result. If it cannot save the file (for example `--root` is not a checkout) it prints the reason and exits 2.

```
portal-drift schema
portal-drift schema --write
```

### skill-check
<!-- gem: cli/skill-check | dc244b6e955f222e -->

Use: `skill-check [--root DIR] [PATH...]`

Checks skill folders (a folder with a `SKILL.md`; a runbook is one) against the Agent Skills format and FlynnOS's own rules, so a bad draft fails in CI before anyone confirms it.

Changes: nothing, it only reads. It makes nothing live: a procedure only goes live when you confirm it.

With no path it looks under `docs/`, `plugins/` and `skills/` of `--root` (default the current folder); with paths it checks those folders. It prints one `FAIL` line per problem and a summary line, and exits 1 if there is any problem, 2 for a usage error or a path that is not a folder.

What it checks:

- **The format:** `SKILL.md` starts with front matter. `name` is 1 to 64 lowercase letters, digits and hyphens, matches the folder name, and does not contain `anthropic` or `claude`. `description` is 1 to 1024 characters with no tags. `compatibility` is at most 500. Only the fields `name`, `description`, `license`, `compatibility`, `metadata` and `allowed-tools` are allowed. The body is under 500 lines, and files it links to exist in the folder.
- **FlynnOS's rules:** every file is UTF-8 text of at most 1 MiB with no hidden characters, at most 50 files, safe paths, no symlinks. The `flynnos-catalogue` line, if present, is under `metadata` and says `desk worker` or `runbook`.
- **A tripwire for secrets:** private-key blocks, well-known token prefixes, JWTs, bearer tokens and `password: value` lines with a real value. Placeholders such as `<token>` pass. It is a tripwire, not a scanner: secret scanning stays on.
- **Runbooks are folders:** a loose `.md` file directly in a `runbooks/` folder is refused; a runbook is `runbooks/<name>/SKILL.md`.

```
skill-check
skill-check docs/runbooks/water-plants
skill-check --root /path/to/checkout
```

## See also

- [flynnosd owner](../command/flynnosd_owner.md): where you confirm a procedure after it passes
- [brief](../mcp-tool/brief.md): the tool every notice from the channel sends you to
