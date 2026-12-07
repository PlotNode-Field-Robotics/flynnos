---
id: flynnos revert-due
kind: cli
summary: flynnos revert-due
spec_hash: b1a340cb15b6add7
---

# flynnos revert-due

Goes back now if a `--try` has run out of time, recording the return as a new `revert` generation. Does nothing otherwise.

```
flynnos revert-due
```

The watcher that `--try` starts does this by itself. The repo has a systemd service and timer (`scripts/flynnos-revert-due.service`, `.timer`) and a launchd agent (`scripts/com.flynnos.revert-due.plist`) that run it at boot and every 30 seconds, so a reboot in the middle of a try still ends up back at the good setup.
