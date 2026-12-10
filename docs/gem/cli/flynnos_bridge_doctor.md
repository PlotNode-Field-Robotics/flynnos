---
id: flynnos bridge doctor
kind: cli
summary: flynnos bridge doctor [--live]
spec_hash: e5f635834554704c
---

# flynnos bridge doctor

`flynnos bridge doctor` checks, on the Mac, how each Claude app reaches FlynnOS, and says in plain words what is wrong. It reads every Claude app's config (both desktop copies and Claude Code), finds each `flynnos` server entry, and checks:

- the ssh line has `BatchMode=yes` and `IdentitiesOnly=yes` (a fail without them), and a `ServerAliveInterval` (a warning);
- it signs in as the `flynnos` user, and ARCADE's host key is already known;
- the key file exists, is a plain file only you can read, and its `.pub` gives the fingerprint ARCADE expects (printed, so it can be listed in `[sextant.ssh_keys]`);
- no two apps share one key;
- the entry is wrapped by `flynnos-bridge`, so sleep or a network change needs no app restart (a warning if not).

Run as the service user (on ARCADE), it also reads that user's `~/.ssh/authorized_keys` and warns about any narrow door (a forced command with `--allow-tools` or an iPhone Shortcut's `--shortcut`) whose options lack `restrict`, or list `port-forwarding` after the last `restrict` (which turns forwarding back on): either way the key could forward a connection to the ledger socket and leave its allowlist out. Comment lines are skipped and option names match in any case; it only ever warns.

An entry wrapped as `flynnos-bridge -- ssh …` is checked through to its ssh line. The fingerprint comes from the `.pub` file next to the key; only `--live` proves ARCADE accepts the key itself.

```sh
flynnos bridge doctor          # the checks above, no network
flynnos bridge doctor --live   # also start each door and do the MCP handshake (20 s limit)
```

It exits 1 when any check fails, 0 otherwise. It never prints or copies a key: only paths, modes and public fingerprints.

Why: a broken door used to show up as an app that silently lost FlynnOS. The doctor turns it into one line that says what to fix (orientation Stage 6).
