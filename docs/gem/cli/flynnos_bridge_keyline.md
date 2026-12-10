---
id: flynnos bridge keyline
kind: cli
summary: flynnos bridge keyline DOOR PUBKEY-FILE [--from LIST] [--expires YYYY-MM-DD] [--worker] [--read-only true|false] [--allow-tools LIST] [--allow-ops LIST] [--exe PATH] [--data FILE]
spec_hash: 38954f7f39fa210b
---

# flynnos bridge keyline

`flynnos bridge keyline DOOR PUBKEY-FILE` prints the whole recommended `authorized_keys` line for one door and one public key, for an admin to add by hand. It never edits `authorized_keys`, and never reads or prints a private key (a private key file is refused).

The line is `restrict,from="...",[expiry-time="YYYYMMDD",]command="flynnos-mcp --data FILE --agent DOOR ..." KEY flynnos-DOOR`:

- `restrict` turns off forwarding, ptys and the rest;
- `from=` is all of `[ssh] allowed_from` unless `--from` narrows it (each must be inside the list; with no list and no `--from` the command refuses);
- `expiry-time` is added when the door has a date (`--expires`, or `[sextant.ssh_expires]`); `--worker` refuses to print a line without one;
- the forced command names the agent (DOOR is an agent name; `flynn` makes the `--human flynn` door), plus `--read-only`, `--allow-tools`, `--allow-ops` when given.

The line goes to stdout; notes go to stderr, starting with `#`: the key's fingerprint to list in `[sextant.ssh_keys]`, and a warning when `[sextant.ssh_keys]` pins a different key for that door. The limits are read from the generated flynnosd.toml (`--flynnosd-target`, else the default place). If that cannot be read or parsed the command refuses; there is no silent default policy. `--no-limits` skips the config on purpose (then `--from` is required, and `--expires` for a worker key).

Safety: sshd runs `command=` through a shell, so `--exe`, `--data`, `--allow-tools` and `--allow-ops` may hold only letters, digits and `. _ , / : -`. The key file must have exactly one key line (comments and blank lines are ignored) whose type matches the key inside it.

```sh
flynnos bridge keyline desk-a ~/.ssh/desk-a.pub
flynnos bridge keyline runner ./runner.pub --worker --expires 2027-01-31 --read-only false --allow-tools brief,comment
```

Why: `flynnos bridge doctor` warns about lines without `from=` or an end date; this prints one that passes (FT-191). Honest limit: this is hygiene and attribution, not containment; whoever has root on the box can still edit the file.
