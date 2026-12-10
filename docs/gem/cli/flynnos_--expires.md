---
id: flynnos --expires
kind: cli
summary: flynnos flag --expires
spec_hash: 827d549ad9a3013b
---

# flynnos --expires

For `flynnos bridge keyline`: the day (`YYYY-MM-DD`) the key stops being accepted. It becomes `expiry-time="YYYYMMDD"`, which sshd enforces itself: the key is refused from the start of that day, in the system time zone. Without it the date comes from `[sextant.ssh_expires]` for that door, if any.

```sh
flynnos bridge keyline runner ./runner.pub --worker --expires 2027-01-31
```

Why: a forgotten worker key should lapse by itself (FT-191). Put the same day in `[sextant.ssh_expires]` so the doctor can tell when the line and the config disagree.
