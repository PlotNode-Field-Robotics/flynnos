---
id: flynnos revert-due
kind: cli
summary: flynnos revert-due
spec_hash: 8a74346021ca5fb3
---

# flynnos revert-due

Goes back now if a `--try` has run out of time, recording the return as a new `revert` generation. Does nothing otherwise.

```
flynnos revert-due
```

The watcher that `--try` starts does this by itself. Run it from a boot script or a timer too, so a reboot in the middle of a try still ends up back at the good setup.
