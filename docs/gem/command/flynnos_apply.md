---
id: flynnos apply
kind: command
summary: Change a machine to match flynnos.toml, try a change with an automatic way back, and go back to an earlier setup
spec_hash: 0db48fd46881b5df
---

# flynnos apply

These are the commands that change a machine: `flynnos apply` makes it match `flynnos.toml`, `flynnos rollback` puts an earlier setup back, and `keep`, `revert-now`, `revert-due` and `try-watch` look after the `--try` safety net. Use them whenever you change a setting, or when a change was a mistake.

An apply works in this order, so a crash never leaves a half-made setup. It reads `flynnos.toml` and works out the files for the machine. It compares them with the files on disk and prints a preview. It asks you. It writes the changed files one by one (each in a temporary file, then renamed, so a reader never sees half a file), and records a new numbered generation. If one write fails, the files written before it are put back.

Only the generated setting files are written (`flynnosd.toml`, `portal.toml`), and `flynnos.toml` itself when a rollback restores it. The data folder is never touched, so no command here can lose your records. Before a file is replaced, the old one stays beside it with `.prev` added, and a hand edit or a replaced `flynnos.toml` is also copied into the `saved` folder of the state folder. A line that looks like a secret is shown as `(hidden)` in the preview.

## Changing settings safely

1. Edit `flynnos.toml`.
2. Run `flynnos check`, then `flynnos apply --dry-run` and read the preview.
3. Run `flynnos apply`. Each preview line ends with what the change needs: `RELOAD` (the Portal rereads it), `RESTART` (the service must restart to use it) or `NEEDS-YES` (you must say yes on purpose). `LIVE` is the label for a line that needs nothing, but no setting uses it today.

`NEEDS-YES` lines are the ones that can open a door or lose records: the data folder (`data_dir`), the whole `store` part, the whole `remote` part, the name of a device's secret (`credential`), and the pop-up terminal's host (a full shell). Read these twice.

Nothing restarts unless you add `--restart`. If the change could cut you off (for example over ssh), use `--try` so it goes back by itself.

Where the change must be recorded, which means as root on Linux or when a file under `/etc/flynnos` is involved, the change is first written into the ledger with who made it and why, and `--why` is required. If the record fails, nothing is written. Who made it comes from the login user, even under `sudo`. A waiting `--try` blocks any other apply or rollback.

## Going back restarts the service

When a `--try` goes back (`revert-due`, `try-watch`, `revert-now`, or a late `keep`) and writes `flynnosd.toml`, it runs `systemctl try-restart flynnosd.service` (on a Mac, `launchctl kickstart -k` for a loaded agent). A service you stopped or never installed stays that way; one that failed on the trial setup is started again. If the restart fails, the files are still back and the command exits 1 saying so. The ledger record of the revert is made after the restart, except that `revert-now` records first when the ledger answers.

## Commands

### flynnos apply
<!-- gem: cli/flynnos apply | d62ce5b70844d04d -->

Use: `flynnos apply [--dry-run] [--yes] [--try SECS] [--expect HASH] [--why TEXT] [--restart] [--unrecorded] [--ledger-data DIR]`

Shows what `flynnos.toml` would change on this machine, and after you say yes writes the generated files and records a new generation.

Changes: the generated `flynnosd.toml` and `portal.toml` on this machine (not data), the `.prev` copies beside them, and the history in the state folder. With `--dry-run`, nothing.

The preview starts with `machine NAME  plan HASH`, then one line per changed setting: `+` added, `-` removed, `~` changed from one value to another. It says `no changes` when the files already match.

Without `--yes` it asks `Apply? [y/N]` (or `Some lines need your yes. Apply anyway?` when a line is `NEEDS-YES`). With no terminal there is nobody to ask, so it refuses with exit 2 and tells you to run again with `--yes`. When nothing needs to change it asks nothing and prints `nothing to do`. On success it prints `wrote PATH` for each file, `kept a copy of what was replaced at PATH`, `recorded generation N`, and `ledger record ID` when it was recorded.

It refuses when the plan changed since the preview, when another change is running (it waits 10 seconds first), when a `--try` is waiting, and when a recorded change has no `--why`. A `flynnos.toml` that the service itself would refuse is refused before anything is touched.

```
flynnos apply --dry-run
sudo flynnos apply --yes --why "raise log level" --restart
```

### flynnos rollback
<!-- gem: cli/flynnos rollback | 45c857e3f7c5163a -->

Use: `flynnos rollback [N] [--yes] [--try SECS] [--why TEXT] [--restart] [--unrecorded] [--ledger-data DIR]`

Puts generation N back (the one before the current one when you give no number) by writing its files again and recording that as a new generation, so history is never erased.

Changes: the generated files and `flynnos.toml` go back to what generation N had, and the file it replaces is copied into the `saved` folder first. Data is not touched. With `--dry-run`, nothing.

It previews and asks exactly like `apply`, and takes the same options, including `--dry-run`. It refuses a generation made for another machine, a number that is not a generation (`is not a generation number`), and `there is no earlier generation to go back to` when you give no number and there is only one. Use `flynnos gen list` to see the numbers.

```
flynnos rollback --dry-run
flynnos rollback 4 --yes --why "the new log level was too noisy"
```

### flynnos keep
<!-- gem: cli/flynnos keep | aabaa7596486228b -->

Use: `flynnos keep`

Keeps a change made with `--try`, before its time runs out. After that the safety net is gone and the change is just the current generation.

Changes: it marks the waiting generation as kept and removes the waiting marker. No setting file is written.

It prints `kept generation N`. With no `--try` waiting it refuses with `there is no --try waiting`. If the time already ran out, it first goes back (like `revert-due`) and then says `too late: the --try ran out and went back`, with the new generation, and exits 1.

```
flynnos apply --yes --try 120
flynnos keep
```

### flynnos revert-now
<!-- gem: cli/flynnos revert-now | e0a673256177d8f8 -->

Use: `flynnos revert-now`

Aborts a waiting `--try` and goes back right now to the generation before it, recorded as a new generation of kind `revert`. Use it when you see the change is wrong and do not want to wait.

Changes: the generated files go back to the earlier generation; the replaced files are copied to the `saved` folder first. Data is not touched.

It prints `the --try is aborted: went back, recorded as generation N`, or `there is no --try waiting`. Where recording is required it records first. If the ledger service is down it goes back anyway with a loud warning, because the way back must not wait.

```
flynnos apply --yes --try 300
flynnos revert-now
```

### flynnos revert-due
<!-- gem: cli/flynnos revert-due | b1a340cb15b6add7 -->

Use: `flynnos revert-due`

Goes back now if a `--try` has run out of time, and does nothing otherwise. It is the safety net behind `--try`, made to be run by a timer, not by you.

Changes: if a `--try` has run out, the generated files go back to the generation before it, recorded as a new `revert` generation. Otherwise nothing.

It prints `the --try ran out: went back, recorded as generation N`, or `nothing to revert`. The ledger record of this revert is made after the fact and never holds it up. The repo has a systemd service and timer (`scripts/flynnos-revert-due.service`, `.timer`, run at boot and every 30 seconds) and a launchd agent (`scripts/com.flynnos.revert-due.plist`) for this, so a reboot in the middle of a try still ends back at the good setup. They only work if you installed them.

```
flynnos revert-due
```

### flynnos try-watch
<!-- gem: cli/flynnos try-watch | fc9d68132587f993 -->

Use: `flynnos try-watch`

The background watcher that `flynnos apply --try SECS` starts for you. It waits for the deadline and, unless you ran `flynnos keep`, goes back to the generation before. You do not run it yourself.

Changes: like `revert-due`, it can put the generated files back when time runs out; it writes nothing before that.

It checks once a second while a `--try` is waiting and keeps trying if a check fails or the lock is busy, so one bad moment cannot drop the safety net. It stops when the revert is done or the try is kept. It starts in its own session, so closing your ssh connection does not stop it. That is the point: a change that cuts you off still undoes itself.

```
flynnos try-watch --state-dir /var/lib/flynnos-config
```

## Options

### flynnos --dry-run
<!-- gem: cli/flynnos --dry-run | ada8de8e8237329f -->

Use: `--dry-run`: apply or rollback, show the preview and change nothing

Prints the preview and stops: no file is written, no generation is recorded, no ledger record is made. Always do this first.

```
flynnos rollback 3 --dry-run
```

### flynnos --yes
<!-- gem: cli/flynnos --yes | cb1473b556403ea3 -->

Use: `--yes`: apply or rollback, do not ask; also says yes to NEEDS-YES lines

Skips the question. It also counts as your yes for `NEEDS-YES` lines, so use it only after you have read the preview. With no terminal, `apply` and `rollback` refuse to run without it.

```
flynnos apply --yes --why "move the health port"
```

### flynnos --try
<!-- gem: cli/flynnos --try | 2d05fdea8d0f44aa -->

Use: `--try` SECS: apply or rollback, go back by itself unless `flynnos keep` comes within SECS seconds

Applies the change, and goes back by itself after SECS seconds unless you run `flynnos keep`. Use it whenever a change could cut you off, such as one made over ssh. SECS must be a whole number above 0.

It needs a generation to go back to, so run a plain `flynnos apply` once first. The way back is owed before the first file is written, so a crash or reboot in the middle still ends in a revert. Going back also restarts `flynnosd.service` when the revert writes `flynnosd.toml`, with or without `--restart`, so the service never stays on the trial setup. Add `--restart` to test a change that needs one. When it starts, it prints the time it will go back by itself.

```
flynnos apply --yes --why "new health port" --try 120
```

### flynnos --expect
<!-- gem: cli/flynnos --expect | 00983aee54cadf6c -->

Use: `--expect` HASH: apply only if the plan hash is exactly this (the one a preview printed)

Applies only if the plan is exactly the one you previewed: the 16 characters printed after `plan`. If `flynnos.toml` or any file on disk changed since, nothing is written and it says `the plan changed since the preview`. The hash covers the machine, the file paths, the new content and what is on disk now.

```
flynnos apply --dry-run          # prints: machine arcade  plan 7b2e91c4d05fa3e8
flynnos apply --yes --expect 7b2e91c4d05fa3e8
```

### flynnos --why
<!-- gem: cli/flynnos --why | ed60b1a4f9f6389f -->

Use: `--why` TEXT: the reason, recorded with the generation and in the ledger (required when the change is recorded)

The reason, kept with the generation, shown by `flynnos gen list` and written into the ledger record. One short sentence is enough. A recorded change is refused without it, before anything is written.

```
flynnos apply --yes --why "text size"
```

### flynnos --restart
<!-- gem: cli/flynnos --restart | 069c75850a9a11fc -->

Use: `--restart`: apply or rollback, restart flynnosd.service afterwards if its file was written

After the files are written, runs `systemctl try-restart flynnosd.service`, only if the `flynnosd.toml` file was written. A service that is not running is not started. Without it nothing restarts: the preview says which lines need a restart and you choose when. It prints `restarted flynnosd.service`.

If the restart fails, the change stays applied and the command says so and points to `journalctl -u flynnosd.service`. With `--try`, the way back is already waiting when the restart runs.

```
flynnos apply --yes --why "raise log level" --restart
```

### flynnos --unrecorded
<!-- gem: cli/flynnos --unrecorded | 8ca61852ef55c278 -->

Use: `--unrecorded`: apply, rollback or config migrate without the ledger record; bootstrap only, for when flynnosd is not running yet; refused while the ledger service answers, and needs --yes (the reason is marked UNRECORDED)

Makes a change without the ledger record. Use it only the first time, when the service is not running yet so there is no ledger to record in. It skips the check that every change is on record, so do not use it to get around a failing record. It needs `--yes` as well, and is refused while the ledger service answers. The reason is stored with the start `UNRECORDED:`, so it stands out in `flynnos gen list`. It only matters where recording is required (root on Linux, or a file under `/etc/flynnos`).

```
sudo flynnos apply --yes --why "first setup" --unrecorded
```

### flynnos --ledger-data
<!-- gem: cli/flynnos --ledger-data | 942fc853bbb09181 -->

Use: `--ledger-data` DIR: the ledger's data dir for the record (default: data_dir in the live flynnosd.toml, else the platform default)

The ledger's data folder, where a recorded change sends its record. You almost never need it: the default is `data_dir` in the `flynnosd.toml` that is running now, else the platform default. `keep`, `revert-now` and `revert-due` use it too.

```
sudo flynnos apply --yes --why "x" --ledger-data /var/lib/flynnos
```

### flynnos --flynnosd-target
<!-- gem: cli/flynnos --flynnosd-target | 0a0e96f9ef7b183d -->

Use: `--flynnosd-target` FILE: where the generated flynnosd.toml goes (default: the config dir's flynnosd.toml)

Chooses where the generated `flynnosd.toml` is written. The default is `flynnosd.toml` in the service's config folder (`/etc/flynnos/flynnosd.toml` on a server). Use it to try a change into a scratch folder. Any path under `/etc/flynnos` counts as needing a ledger record.

```
flynnos apply --dry-run --flynnosd-target ./try/flynnosd.toml
```

### flynnos --portal-target
<!-- gem: cli/flynnos --portal-target | 80be68e181c048b1 -->

Use: `--portal-target` FILE: where the generated portal.toml goes (default: beside flynnos.toml)

Chooses where the generated `portal.toml` is written. The default is `portal.toml` in the same folder as `flynnos.toml`. The Portal reads this file when it exists, and `flynnos.toml` itself when it does not.

```
flynnos apply --dry-run --portal-target ./try/portal.toml
```

## See also

- [flynnos](../command/flynnos.md): the options every command shares
- [flynnos check](../command/flynnos_check.md): look before you apply, and read the history
