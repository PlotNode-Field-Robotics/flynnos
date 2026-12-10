---
id: flynnosd.ssh.allowed_from
kind: config-key
summary: flynnosd config key `ssh.allowed_from`
spec_hash: 6e0551d9b8c73edd
---

# flynnosd.ssh.allowed_from

`[ssh] allowed_from` lists where an SSH key may be used from: addresses, CIDR blocks or host-name patterns (letters, digits, `.-_`, `*`, `?`; no `!`). Every FlynnOS-managed line of the service user's `authorized_keys` should carry `from="..."` inside it. `flynnos bridge doctor` warns on a managed line with no `from=`, or with a `from=` pattern outside this list, and `flynnos bridge keyline` uses it as the default `from=`.

```toml
[ssh]
allowed_from = ["192.0.2.0/24", "100.64.0.0/10", "*.lan.example"]
```

Use only your own home ranges (the example uses documentation ranges). OpenSSH enforces `from=` itself (sshd(8), AUTHORIZED_KEYS FILE FORMAT); this list is what the doctor and the generator check against. Up to 32 entries.

Why: a stolen key should work only from the home networks (FT-191). Honest limit: hygiene and attribution, not containment, while an admin can edit `authorized_keys`.
