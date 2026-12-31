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
| `Stop` | silent, unless `FLYNNOS_ANCHOR_STOP_REMIND=1` (then one non-blocking reminder: release with a typed wait, or return the work order with every done-line answered) |

`PreCompact` and `PreToolUse` are not registered: they print nothing today. They come back with the deferred retraction gate (blocking world-changing Bash while a safety retraction is pending), which needs the live chain.

## Calling `brief` for you

To turn it on, set `FLYNNOS_ANCHOR_BRIEF_CMD` to the command that starts the FlynnOS MCP server on stdio (the line your MCP config runs), for example in Claude Code's settings:

```json
{"env": {"FLYNNOS_ANCHOR_BRIEF_CMD": "ssh flynnos-mcp-host"}}
```

Use your own line: an ssh host whose key runs the server, or `flynnos-mcp --data <data dir>/disc.seg` on the machine that holds the ledger. Without it the hook cannot reach FlynnOS and only adds the reminder. To turn it off, remove it. At each session start, including after a compaction, the hook then calls `brief` and puts the answer in context, passing Claude Code's session id as `client_session` (and `lost_context` after a compaction). Subagents still get only the reminder. It adds at most 9,500 characters (Claude Code keeps only a preview past 10,000), safety rules, retractions and the job card first; if something does not fit, the first line says so and gives the `brief` call for all of it.

The command is split on spaces and run without a shell (use a wrapper script if an argument holds a space). It does its own sign-in: the hook reads no key or token, writes no file and prints neither the command nor its errors. If it fails, is refused or takes over 8 seconds, the ordinary reminder is added. A server without `client_session` support refuses it, so there you get the reminder. The status line does not count the hook's call.

## Status line (optional, a user setting)

```json
{"statusLine": {"type": "command", "command": "flynnos-anchor statusline"}}
```

Shows `FlynnOS: oriented` or `FlynnOS: call brief`, judged from the last 512 KiB of the session transcript only: a `brief` call older than that window shows "call brief".

Details: `docs/gem/cli/flynnos-anchor_hook.md` and `flynnos-anchor_statusline.md`.
