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
allowed_from = ["192.0.2.0/24", "203.0.113.0/24", "*.lan.example"]
```

A host-name pattern entry only contains a `from=` pattern that it matches as a pattern: `*` in a `from=` is covered only by `*` here, and `?` only by `?` or `*` (so `desk?.x` is inside `desk*.x`, not the other way round). Use only your own home ranges (the example uses documentation ranges). OpenSSH enforces `from=` itself (sshd(8), AUTHORIZED_KEYS FILE FORMAT); this list is what the doctor and the generator check against. Up to 32 entries.

Why: a stolen key should work only from the home networks (FT-191). Honest limit: hygiene and attribution, not containment, while an admin can edit `authorized_keys`.
