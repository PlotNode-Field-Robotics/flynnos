---
id: flynnos --state-dir
kind: cli
summary: flynnos flag --state-dir
spec_hash: 5035531f38c571d9
---

# flynnos --state-dir

Where generations, the `--try` marker and saved copies live. Default: `$FLYNNOS_STATE_DIR`, else the user's state dir (`~/.local/state/flynnos/config`), or `/var/lib/flynnos-config` as root.

It is setup history, not data: it is separate from the data dir on purpose, so a rollback can never reach your records.
