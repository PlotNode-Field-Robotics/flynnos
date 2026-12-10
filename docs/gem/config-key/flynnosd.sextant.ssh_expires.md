---
id: flynnosd.sextant.ssh_expires
kind: config-key
summary: flynnosd config key `sextant.ssh_expires`
spec_hash: 1154cdc0ad4c3664
---

# flynnosd.sextant.ssh_expires

`[sextant.ssh_expires]` gives a worker key an end date: one line per agent, `agent = "YYYY-MM-DD"`. The agent must already be listed in `[sextant.ssh_keys]`. The day goes into that key's `authorized_keys` line as `expiry-time="YYYYMMDD"`, which sshd enforces itself: from the start of that day (system time zone) the key is refused. `flynnos bridge doctor` warns when a line lacks it, differs from it, or is past or within 14 days of it; `flynnos bridge keyline` writes it.

```toml
[sextant.ssh_keys]
runner = "SHA256:..."

[sextant.ssh_expires]
runner = "2027-01-31"
```

To renew, change the date with `flynnos apply` and replace the line's `expiry-time` by hand.

Why: a forgotten worker key should lapse by itself (FT-191).
