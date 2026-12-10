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

On the same read it checks the key limits (FT-191), for every FlynnOS-managed line (its forced command runs `flynnos-mcp`, or its key is listed in `[sextant.ssh_keys]`): a line with no `from=` is a warning, so is a `from=` pattern that is not inside `[ssh] allowed_from`, and so is a worker key (one with an end date in `[sextant.ssh_expires]` or an `expiry-time=` option) that is past its date, ends within 14 days, or whose line lacks the `expiry-time` the config asks for. The limits are read from the generated flynnosd.toml (`--flynnosd-target`, else the default place); if it cannot be read or parsed, the doctor prints one warning saying the limits were NOT checked and why. An `expiry-time` is read strictly (`YYYYMMDD`, `YYYYMMDDHHMM` or `YYYYMMDDHHMMSS`, each with an optional `Z` for UTC) and anything else is flagged; it is compared as a whole value with the config's day, and "now" is the machine's local time (from `date`; a `Z` time is compared with UTC). A warning names the line number and the agent, never the key; text taken from the file is shown with control characters escaped.

An entry wrapped as `flynnos-bridge -- ssh …` is checked through to its ssh line. The fingerprint comes from the `.pub` file next to the key; only `--live` proves ARCADE accepts the key itself.

```sh
flynnos bridge doctor          # the checks above, no network
flynnos bridge doctor --live   # also start each door and do the MCP handshake (20 s limit)
```

It exits 1 when any check fails, 0 otherwise. It never prints or copies a key: only paths, modes and public fingerprints.

Why: a broken door used to show up as an app that silently lost FlynnOS. The doctor turns it into one line that says what to fix (orientation Stage 6).
