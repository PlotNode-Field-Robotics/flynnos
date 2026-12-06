---
id: flynnosd secrets show-meta
kind: cli
summary: flynnosd secrets show-meta NAME
spec_hash: 5580e6d74f796f19
---

# flynnosd secrets show-meta

Shows one secret's details (kind, size, dates, rotations), never its value.

```
flynnosd secrets show-meta ha.admin-token
```

Why: a safe way to check "is this the one I think it is, and when did I last change it".
