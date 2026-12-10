---
id: flynnos-anchor statusline
kind: cli
summary: flynnos-anchor statusline
spec_hash: b5e7f2fb1158b485
---

# flynnos-anchor statusline

`flynnos-anchor statusline` prints the one short line Claude Code shows at the bottom of the screen. Set it in Claude Code's settings:

```json
{"statusLine": {"type": "command", "command": "flynnos-anchor statusline"}}
```

It reads the status JSON on stdin and prints, for example, `FlynnOS: oriented | <model name>` or `FlynnOS: call brief | <model name>`. "Oriented" means the last 512 KiB of the session transcript show a FlynnOS `brief` call since the last compaction; it is a best-effort local check, not a promise. The 512 KiB window is a hard limit: a `brief` call older than it, in a very long session, shows `call brief` again. Each transcript line is parsed as JSON: only an assistant tool call to a flynnos `brief` tool counts, and only a real compaction entry resets it. The same words in text, a reminder, a tool search or a tool result count for nothing. The transcript is read only to look for that tool name, and nothing from it is printed.

Local state only: no network, no ledger call, no keys. A live line (ticket in focus, drift since your marker) needs the chain and is not built yet.

Why: Flynn can see at a glance whether this session has oriented, instead of finding out from a wrong answer (orientation Stage 1, FT-199).
