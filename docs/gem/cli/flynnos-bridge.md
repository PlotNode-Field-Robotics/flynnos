---
id: flynnos-bridge
kind: cli
summary: flynnos-bridge [--] COMMAND [ARGS...]
spec_hash: 1af2d86d6fa618a7
---

# flynnos-bridge

`flynnos-bridge` keeps a Claude app's FlynnOS door alive. The app runs it in front of its usual ssh line. When the Mac sleeps or the network changes, ssh ends; the bridge starts it again (waiting 1 s, then longer, up to 30 s), replays the app's handshake, and the app carries on without a restart.

- A call that was running when the line dropped gets an answer saying so: call it again (and read before retrying a write).
- While ARCADE cannot be reached, `brief` returns the last signed card marked `offline` and `snapshot` with its age; everything else says FlynnOS is not reachable right now.

In the app's config (`command` and `args`):

```json
"flynnos": {"command": "/usr/local/bin/flynnos-bridge",
            "args": ["--", "/usr/bin/ssh", "-T", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
                     "-i", "~/.ssh/<surface key>", "-o", "ServerAliveInterval=15", "flynnos@<host>"]}
```

`flynnos bridge doctor` checks the ssh part of the line. A connection that stays open but stops answering is left to ssh's `ServerAliveInterval` (keep it in the line).

Why: the apps used to lose FlynnOS after the Mac slept, and only a restart brought it back (orientation Stage 6).
