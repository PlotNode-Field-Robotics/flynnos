---
id: flynnos-channel
kind: cli
summary: flynnos-channel run --config FILE
spec_hash: de4bc555c1a7deee
---

# flynnos-channel

`flynnos-channel` is a Claude Code channel: a small helper that Claude Code starts alongside a session and that pushes short notices into it, so Claude does not have to ask "where are we?". Today it sends two kinds of notice:

- **CI red on main** (and a second one when it recovers), from the GitHub state PERISCOPE already keeps in `brief`;
- **a retraction** that needs an answer: something the session was shown has since changed. The notice says to call `brief` and reconcile.

Each notice is one plain line. Text that came from GitHub is cleaned first (angle brackets, quotes and control characters removed, cut short) so it cannot pretend to be part of the message. Notices are nudges only: the chain stays the source, nothing is acknowledged here, and a notice that is lost is simply found again by the next `brief`.

It is read-only. It reaches FlynnOS through its own door and may call only `brief`, `find`, `get` and `history`; every other tool is refused inside the program before it is sent, so it cannot write to the ledger. It also drops the `reconcile` argument from every `brief` call, because that is how a `brief` acknowledges a retraction. This is a check inside the program, not the lock: give the door key read-only rights on the FlynnOS server too, so a changed or replaced binary still cannot write. It listens to nothing from the session (one-way, no reply tool, no permission relay).

Not built: "job done" notices. They depend on `start_job` (MCP Tasks, FT-200), which is not agreed yet.

Channels are a research preview in Claude Code. A custom channel is not on the approved list, so a session loads it with the development flag, in an interactive session (the flag is ignored with `-p`):

```sh
claude --dangerously-load-development-channels server:flynnos-channel
```

with this in the project's `.mcp.json`:

```json
{"mcpServers": {"flynnos-channel": {"command": "flynnos-channel",
  "args": ["run", "--config", "/path/to/channel.json"]}}}
```

The config (JSON, on the Mac, never in a repo) names the door and how often to look:

```json
{"door": ["/usr/bin/ssh", "-T", "flynnos-channel-host"], "interval_s": 30}
```

`door` is the command for a read-only door with its own key; `interval_s` is 5 to 3600 seconds (default 30). A door that drops is opened again on the next round. It runs on the same machine as Claude Code, never on GitHub.

Limits worth knowing: retractions are worked out per session, and this adapter reads them for its own door session, so it shows what changed since the adapter last looked, not since a particular Claude session last looked; the next `brief` in that session gives the exact list. A notice that says a retraction "changed after this channel last read it" means the adapter's own session, not the Claude session. When `brief` has no GitHub state (PERISCOPE unreadable or empty) the adapter treats CI as unknown: it sends no "recovered" notice and does not repeat a red one when the state returns. A fixed word, `door-error`, goes to stderr when the door fails, so a dead door can be told from no news. If the session's organization has channels switched off, or the session was not started with the flag, Claude Code drops the notices without an error. Claude Code may change the channel contract while it is a preview; that is why this is its own program and not part of the MCP server.

Why: push instead of polling, as one of the orientation build's extras (FT-210, Stage 11), kept isolated so a change in the preview cannot affect the core.
