---
id: flynnosd.sextant.ssh_identity
kind: config-key
summary: flynnosd config key `sextant.ssh_identity`
spec_hash: da216c98e78d88af
---

# flynnosd.sextant.ssh_identity

`[sextant] ssh_identity` says what the SSH key check does: `off`, `warn` or `enforce`. Default `warn`: a key listed in `ssh_keys` is served as its own agent; an unlisted key, a missing key or a key that disagrees with `--agent` still gets in, and `brief` shows it under `actor.key` (`check`: match, mismatch, unlisted or missing). `enforce` refuses those at the door with a message that says what to fix. Turning it to `enforce` is the owner's switch, after every surface shows `match`. While it is `enforce`, a marker file beside the settings keeps every hub in enforce even if the settings file goes missing (it fails closed). SSH certificates are not supported: list plain keys.

```toml
[sextant]
ssh_identity = "warn"
```

Why: the same warn-then-enforce path as the gate, so listing the keys never locks a surface out by surprise.
