---
id: flynnosd --rotate
kind: cli
summary: flynnosd flag --rotate
spec_hash: f29ef1b8c589f39d
---

# flynnosd --rotate

Belongs to `flynnosd sextant keygen`. Replaces the existing card signing key instead of refusing, and keeps the old public key listed as `prev`.

```
flynnosd sextant keygen --rotate
```

With no key yet it simply makes one. Any other command refuses the flag.
