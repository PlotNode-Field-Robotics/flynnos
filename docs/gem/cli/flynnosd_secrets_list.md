---
id: flynnosd secrets list
kind: cli
summary: flynnosd secrets list
spec_hash: 8d87e0a5b07a7ba8
---

# flynnosd secrets list

Lists the device secrets this box holds: name, kind, size, when it last changed and how many times it was rotated. It never prints a value.

```
flynnosd secrets list
```

Why: you should be able to see what is stored, and how stale it is, without any chance of the screen or a log picking up a password.
