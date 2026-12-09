---
id: flynnosd.sextant.principals
kind: config-key
summary: flynnosd config key `sextant.principals`
spec_hash: 349ea845e1301eb5
---

# flynnosd.sextant.principals

`[sextant] principals` lists the known surface names (one forced-command key each). A caller whose name is not listed is served normally, but health notes `unknown_principal`. Names are letters, digits, `.`, `_`, `-`, up to 48 characters, not `remote-` or human names, no repeats, at most 32. Default `desk-a desk-b code hook phone runner`.

```toml
[sextant]
principals = ["desk-a", "desk-b", "code", "hook", "phone", "runner"]
```
