---
id: flynnosd secrets add
kind: cli
summary: flynnosd secrets add NAME [--kind KIND]
spec_hash: 028caad732d7c2f0
---

# flynnosd secrets add

Stores a new device secret. The value is read from standard input, never from the command line, so it does not land in your shell history or the process list. On a terminal typing is not shown. A key file (a `-----BEGIN ... PRIVATE KEY-----` block) is read as one value when piped in.

```
flynnosd secrets add ha.admin-token --kind token
cat id_ed25519 | flynnosd secrets add nuc.key --kind key
```

It refuses a name that is taken (use `edit` or `rotate`) and a value under 8 characters. Secrets live in `<data>/secrets/` (mode 0700), which is never exported or backed up.

Why: device configs only ever name a credential; the value lives here and nowhere else.
