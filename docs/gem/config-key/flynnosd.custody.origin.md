---
id: flynnosd.custody.origin
kind: config-key
summary: flynnosd config key `custody.origin`
spec_hash: 8fef7c115e38b038
---

# flynnosd.custody.origin

`[custody] origin` is the log's name: the first line of every signed checkpoint and the name of the key that signs it (the C2SP signed-note key name). Default `flynnos/disc`. A schema-less URL-like name unique to this box is best (for example `log.example/home`); it need not be reachable. No spaces, no `+`, at most 200 characters, and it may not start with `flynnos-card` (that keeps a checkpoint signature apart from a card signature made with the same key).

```toml
[custody]
origin = "log.example/home"
```

Changing it starts a new key name: the next checkpoint adds a new line to `<data dir>/checkpoints/vkeys`, and older checkpoints still verify under their old name. Set it once, before checkpoint lines are copied anywhere outside the box.

Why: outside witnesses tell logs apart by this name, so two boxes must never share one.
