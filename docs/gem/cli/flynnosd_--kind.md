---
id: flynnosd --kind
kind: cli
summary: flynnosd flag --kind
spec_hash: 7d9bf968f9029164
---

# flynnosd --kind

`secrets add --kind` says what a secret is: `token`, `password`, `key` or `other` (default `token`). It only labels the secret in `secrets list`; it changes nothing about how the value is stored or masked.

```
flynnosd secrets add nuc.key --kind key
```
