---
id: flynnosd --generate
kind: cli
summary: flynnosd flag --generate
spec_hash: 521bcac94836f811
---

# flynnosd --generate

`secrets rotate --generate` makes FlynnOS choose the new value: 32 random bytes as 64 hex characters, taken from the system's random source and printed once.

```
flynnosd secrets rotate ha.admin-token --generate
```

Why: a person-chosen password is weaker than a random one. The value is shown once and wiped from FlynnOS's own memory right after, so put it into the device immediately.
