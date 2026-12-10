---
id: flynnosd.sextant.ssh_keys
kind: config-key
summary: flynnosd config key `sextant.ssh_keys`
spec_hash: d02632354f40bc97
---

# flynnosd.sextant.ssh_keys

`[sextant.ssh_keys]` says which SSH key is which surface: one line per agent, the key's fingerprint as `ssh-keygen -lf key.pub` prints it. On the SSH door the key you signed in with then decides who you are, instead of the `--agent` name in the forced command. Fingerprints are public, never keys. One key per surface: the same fingerprint twice is refused. `flynn` is the `--human` door: that key works only with `--human`, and no key turns an agent into Flynn. The SSH server must have `ExposeAuthInfo yes` for the service user, or no key arrives (see `ssh_identity`).

```toml
[sextant.ssh_keys]
desk-a = "SHA256:..."
code = "SHA256:..."
```

Why: a copied key line or a wrong app config used to sign in as whatever name its forced command said. Now the key itself is the identity (orientation Stage 6).

A worker key can also end by itself: see `sextant.ssh_expires`. Where a key may be used from is `ssh.allowed_from`; `flynnos bridge keyline` prints a whole `authorized_keys` line with both.
