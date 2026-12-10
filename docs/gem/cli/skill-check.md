---
id: skill-check
kind: cli
summary: skill-check [--root DIR] [PATH...]
spec_hash: dc244b6e955f222e
---

# skill-check

`skill-check` looks at every skill folder in the repo and says whether it is well formed. A skill folder is a folder with a `SKILL.md` in it. The runbooks in `docs/runbooks` are skill folders too: one runbook is `docs/runbooks/<name>/SKILL.md`, plus any files it links to.

```sh
skill-check                         # everything under docs/, plugins/ and skills/
skill-check docs/runbooks/restore-sea
skill-check --root /path/to/checkout
```

It prints one `FAIL` line per problem (folder, file, line, what is wrong) and exits 1 if there is any, 2 on a usage error. CI runs it as the `skill-check` job, which is part of the `ci` check.

What it checks:

- **The Agent Skills format.** `SKILL.md` starts with front matter; `name` is lowercase letters, digits and hyphens, at most 64, equal to the folder name, with no reserved word (`anthropic`, `claude`); `description` is 1 to 1024 characters with no XML tags; only the fields the format has are used (`name`, `description`, `license`, `compatibility`, `metadata`, `allowed-tools`); the body is under 500 lines; every file the body links to is in the folder (links inside code fences are not read).
- **What FlynnOS will serve.** Every file is UTF-8 text of at most 1 MiB with no hidden characters (zero-width, bidi, tag, control), at most 50 files, safe relative paths, no symlinks, `SKILL.md` only at the top. It uses the same front-matter reader as the server, so CI and ARCADE agree.
- **The `flynnos-catalogue` line (F-074).** A plain `key: value` line directly under `metadata`; the words are `desk` and `worker` (one or both), or `runbook` alone (listed nowhere, loaded by its address). No line means no catalogue. A misspelt word, an empty value or a line in the wrong place is a failure, because the server would otherwise read it as "no catalogue" without saying so.
- **A tripwire for secrets.** Private-key blocks, tokens with well-known prefixes, JWTs, bearer tokens and `password: <literal>` style lines. Placeholders such as `<token>` and `$TOKEN` pass. The repo's own secret scanning stays on; this only catches a draft before it is committed.
- **Runbooks are skill folders.** A loose `.md` file directly in a `runbooks/` folder fails.

The format is checked against the open Agent Skills specification (agentskills.io/specification) and Anthropic's Agent Skills documentation.

It only says whether a draft is well formed. It never makes a procedure live: that happens only when Flynn confirms it.

Why: runbooks and procedures are one format (R9), so the same file can be read by Claude, served by ARCADE and shown to Flynn in the Portal. A malformed one would fail only when someone needed it; this fails the pull request instead.
