# flynnos-anchor (Claude Code plugin)

Reminds a Claude Code agent to call the FlynnOS `brief` tool at session start, after a compaction, and in every subagent. The logic is the small `flynnos-anchor` binary (`crates/flynnos-anchor`); this folder only wires Claude Code's hooks to it.

## The plugin does not install the binary

Install it one of two ways:

1. On `PATH`: `cargo install --path crates/flynnos-anchor` (puts `flynnos-anchor` in `~/.cargo/bin`).
2. Prebuilt, inside the plugin: copy the binary to `bin/flynnos-anchor` in this plugin's folder (`${CLAUDE_PLUGIN_ROOT}/bin`). `hooks/run.sh` looks there first, then on `PATH`.

If neither is found, the hook prints a one-line warning ("the flynnos-anchor binary is not installed") at every session start and subagent start (the Stop hook stays quiet), and does nothing else. The plugin's own `bin/` is used only when Claude Code sets `CLAUDE_PLUGIN_ROOT`; a `bin/` in the working directory is never run. It never blocks the work. Check with `flynnos-anchor version`.

## What is registered

| event | effect |
|---|---|
| `SessionStart` (startup, resume, clear, compact) | adds the wake rule; after a compaction, says to call `brief` again |
| `SubagentStart` | adds the one-line rule for the subagent |
| `Stop` | silent, unless `FLYNNOS_ANCHOR_STOP_REMIND=1` (then one non-blocking checkpoint reminder) |

`PreCompact` and `PreToolUse` are not registered: they print nothing today. They come back with the deferred retraction gate (blocking world-changing Bash while a safety retraction is pending), which needs the live chain.

## Status line (optional, a user setting)

```json
{"statusLine": {"type": "command", "command": "flynnos-anchor statusline"}}
```

Shows `FlynnOS: oriented` or `FlynnOS: call brief`, judged from the last 512 KiB of the session transcript only: a `brief` call older than that window shows "call brief".

Details: `docs/gem/cli/flynnos-anchor_hook.md` and `flynnos-anchor_statusline.md`.
