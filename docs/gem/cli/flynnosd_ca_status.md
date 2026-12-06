---
id: flynnosd ca status
kind: cli
summary: flynnosd ca status
spec_hash: 17e26a2e969b0957
---

# flynnosd ca status

Shows the CA's fingerprint, the certificate lifetime and the `source_address` that goes into every cert. Exit 3 if there is no CA yet.

```
flynnosd ca status
```

Use it to check that the fingerprint matches what your hosts trust.
