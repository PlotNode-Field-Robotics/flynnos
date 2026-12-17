---
id: flynnos migrate
kind: command
summary: Make the one settings file, flynnos.toml, out of the old flynnosd.toml and Mac settings files
spec_hash: 3a498d07d8a4fd14
---

# flynnos migrate

FlynnOS used to keep its settings in two places: `flynnosd.toml` on ARCADE and a settings file on the Mac. The new way is one file, `flynnos.toml`, that makes both. You use these commands once, to move over. `flynnos migrate` only reads the old files and prints a new `flynnos.toml` (or writes it where you say). `flynnos config migrate` is the real move on ARCADE: it writes `flynnos.toml` next to the live `flynnosd.toml`, keeps a copy of the old file, and can undo it.

Nothing here edits your old files or restarts anything. Even so, treat the new file as important from the moment it exists: after the move, changes go through `flynnos apply` ([flynnos apply](../command/flynnos_apply.md)), which overwrites `flynnosd.toml` from `flynnos.toml`. Hand edits to `flynnosd.toml` after that are lost.

Comments in the old files do not carry over. Settings that name a secret file keep the file name; the secret itself is never in either file.

## Commands

### flynnos migrate
<!-- gem: cli/flynnos migrate | eacff04d52f03440 -->

Use: `flynnos migrate [--flynnosd FILE] [--portal FILE] [--out FILE] [--force]`

Reads today's `flynnosd.toml` and the Mac's settings file and turns them into a starting `flynnos.toml`.

Changes: nothing, unless you give `--out`; then it writes that one new file. The old files are never touched.

Each key goes to its place. `time_zone` goes under `[home]`, `[[device]]` stays, and every other `flynnosd.toml` key goes under `[service]`. `[connectors]` and `[portal]` from the Mac file are kept. With both files it adds `[machine.arcade]` and `[machine.mac]`, so each machine writes only its own file. The new text is parsed and checked before it is shown, and the start of the file says it was made by `flynnos migrate`.

It reads the files named by `--flynnosd` and `--portal`. Without them, it reads the config dir's `flynnosd.toml` and the Mac settings file if they exist, and carries on quietly without one that does not. A file you name that cannot be read is an error. With neither file it stops: nothing to read. It refuses a Mac file that already looks like a `flynnos.toml` (it has `schema`, `home`, `service`, `device` or `machine`), and one with a key it has no place for.

It does not yet read the ssh keys file, the Claude desktop JSON or the service unit.

With no `--out` it prints the new file. With `--out` it writes the file (readable only by you) and prints `wrote FILE; preview what it would generate with flynnos apply --dry-run`. It refuses a path under `/etc/flynnos`: use `flynnos config migrate` there. It refuses a file that exists unless you add `--force`.

```
flynnos migrate --flynnosd /etc/flynnos/flynnosd.toml --portal ~/.config/flynnos/flynnos.toml --out flynnos.toml
flynnos migrate --portal old.toml
```

### flynnos config migrate
<!-- gem: cli/flynnos config migrate | bd0f1de13eb9f568 -->

Use: `flynnos config migrate [--flynnosd FILE] [--out FILE] [--why TEXT] [--undo] [--dry-run] [--unrecorded] [--ledger-data DIR]`

On ARCADE: makes `flynnos.toml` from the live `flynnosd.toml`, so settings can change through `flynnos apply` and not by hand.

Changes: writes the new `flynnos.toml` and a copy of the old file as `flynnosd.toml.pre-migrate`. The live `flynnosd.toml` is not touched until the first `flynnos apply`. With `--dry-run` it changes nothing. With `--undo` it puts the old file back.

Before writing, it checks the round trip: the new file, for this machine, must generate the same `flynnosd.toml`, setting for setting. If not, it stops and nothing is changed. The new file starts with `[machine.NAME] runs = ["flynnosd"]` for this machine, so only `flynnosd.toml` is generated. The machine is `arcade` on Linux unless you pass `--machine` to the command.

The old file is read from `--flynnosd`, else from where `flynnos apply` would write it. The new file goes to `--out`, else to the usual `flynnos.toml` place (`/etc/flynnos/flynnos.toml` for root on Linux). It refuses if that file already exists, or if the `.pre-migrate` copy already exists: move it away, or undo first.

As root on Linux, or on any path under `/etc/flynnos`, the move is one recorded change in the ledger: who did it and why. It needs `--why "..."` and refuses without a reason, and if the record fails nothing is written. `--unrecorded` skips that record: only for the first set-up, when the ledger service is not running, and only together with `--yes`. It is refused while the ledger service answers. `--ledger-data DIR` says where the ledger's data folder is. The reason then says UNRECORDED.

When it is done it prints that the new file is written and the old one untouched, and tells you to run `flynnos apply --dry-run`, which should say no changes.

```
flynnos config migrate --dry-run
sudo flynnos config migrate --why "move ARCADE to flynnos.toml"
flynnos apply --dry-run
```

`--dry-run` prints the new file followed by the line `# round trip checked: this generates the same flynnosd.toml; nothing was written`.

## Options

### --flynnosd
<!-- gem: cli/flynnos --flynnosd | 5e945839a6f74259 -->

Use: `--flynnosd` FILE: migrate, the flynnosd.toml to read

For `migrate` and `config migrate`: the `flynnosd.toml` to read.

For `flynnos migrate` the default is the one in the config dir, if there is one. For `flynnos config migrate` the default is the file `flynnos apply` would write.

```
flynnos migrate --flynnosd ./old-flynnosd.toml
```

### --portal
<!-- gem: cli/flynnos --portal | 03937999ed1a97c7 -->

Use: `--portal` FILE: migrate, the PORTAL flynnos.toml to read

For `migrate`: the Mac's settings file (the PORTAL `flynnos.toml`) to read.

The default is `$FLYNNOS_CONFIG`, else `$XDG_CONFIG_HOME/flynnos/flynnos.toml`, else `~/.config/flynnos/flynnos.toml`, if that file exists. A file named here that cannot be read is an error.

```
flynnos migrate --portal ~/.config/flynnos/flynnos.toml
```

### --out
<!-- gem: cli/flynnos --out | 3e73206917870e07 -->

Use: `--out` FILE: migrate, where to write the new flynnos.toml (default: print it); config migrate: default is --config

Where to write the new `flynnos.toml`.

For `flynnos migrate`, without it the new file is printed and nothing is written; with it the file is written there, and a file that already exists is refused unless you add `--force`. A path under `/etc/flynnos` is refused: use `flynnos config migrate`. For `flynnos config migrate` the default is the usual `flynnos.toml` place, and an existing file is never replaced, even with `--force`.

```
flynnos migrate --portal old.toml --out flynnos.toml
```

### --force
<!-- gem: cli/flynnos --force | 90f934de4d30db97 -->

Use: `--force`: migrate, overwrite an existing --out file

For `migrate`: lets `--out` replace a file that already exists.

Be careful: the old file is gone afterwards, with no copy. Keep your own copy of a `flynnos.toml` you have edited by hand. It has no effect on `config migrate`, which never replaces a file.

```
flynnos migrate --portal old.toml --out flynnos.toml --force
```

### --undo
<!-- gem: cli/flynnos --undo | 5b464894393f6753 -->

Use: `--undo`: config migrate, put flynnosd.toml back as it was and set flynnos.toml aside (with --dry-run: only say what it would do)

For `config migrate`: puts `flynnosd.toml` back exactly as it was before the migration, and sets `flynnos.toml` aside as `flynnos.toml.undone`.

Be careful: this also throws away any setting you changed with `flynnos apply` since the move. The `flynnosd.toml` that was live is kept as `flynnosd.toml.prev`, so nothing is deleted. It needs the `.pre-migrate` copy, refuses if `flynnos.toml` is gone or `flynnos.toml.undone` already exists, and, like the move, needs `--why` when it is recorded. With `--dry-run` it makes every check and only says what it would do. When it is done it reminds you that `flynnosd` is still running the old setup: restart it if the file changed.

```
sudo flynnos config migrate --undo --why "back to the hand-edited file"
```

## See also

- [flynnos apply](../command/flynnos_apply.md): how settings change once `flynnos.toml` exists
- [flynnos check](../command/flynnos_check.md): check the file you made
