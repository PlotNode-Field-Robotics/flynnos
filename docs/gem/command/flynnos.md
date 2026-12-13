---
id: flynnos
kind: command
summary: The command that keeps one file, flynnos.toml, as the source of every FlynnOS setting file, and the options shared by all its commands
spec_hash: 843355c5a7960595
---

# flynnos

`flynnos` is the command you use to change FlynnOS settings in a safe way. You write your settings once, in one file called `flynnos.toml`. `flynnos` turns that file into the real setting files for each machine (`flynnosd.toml` for the service, `portal.toml` for the Portal), shows you what would change, writes the files, and remembers every version so you can go back.

You touch it every time you change a setting, and when a change goes wrong. The usual round is: edit `flynnos.toml`, run [flynnos check](../command/flynnos_check.md), run `flynnos apply --dry-run` to see the change, then [flynnos apply](../command/flynnos_apply.md). The other `flynnos` commands are on those two pages and, for `bridge` and `migrate`, on their own pages.

This page holds the options every command shares (which file, which machine, where the history lives) and the two commands that only tell you about the program.

Only generated setting files are ever written. The data folder (your records) is never touched, so nothing here can lose data.

When a command is refused, it prints `flynnos: ` and the reason on the error output. It exits 1 when it understood you but refused (a bad file, a plan that changed), and 2 when the command line is wrong (an unknown flag or command, a flag with no value).

## Options

### flynnos --config
<!-- gem: cli/flynnos --config | c39fe9b1bfcc3489 -->

Use: `--config` FILE: the flynnos.toml (default: $FLYNNOS_CONFIG, else ~/.config/flynnos/flynnos.toml)

Chooses which `flynnos.toml` to read. Without it, `flynnos` uses `$FLYNNOS_CONFIG` if that is set. Then, when you run as root on Linux, it uses `flynnos.toml` in the service's config folder (`/etc/flynnos`). Then `$XDG_CONFIG_HOME/flynnos/flynnos.toml`, and last `~/.config/flynnos/flynnos.toml`. If none of these can be worked out, it stops and asks for `--config FILE`.

Changes: nothing, it only chooses a file.

```
flynnos check --config ./try/flynnos.toml
```

### flynnos --machine
<!-- gem: cli/flynnos --machine | b8b7567e85c8a110 -->

Use: `--machine` NAME: which machine to resolve for (default: $FLYNNOS_MACHINE, else mac on macOS and arcade on Linux)

Chooses which machine the commands work for, so that machine's `[machine.NAME]` overrides are merged into the settings. Without it, `flynnos` uses `$FLYNNOS_MACHINE`, else `mac` on macOS and `arcade` on Linux. A name is lower-case letters, digits and dashes, starts with a letter, and is at most 32 long.

If the file declares any machines, a name that is not one of them is refused, so a typo cannot quietly give you the base settings. The refusal lists the known names. If the file declares none, every name gets the base.

`flynnos check` ignores this option: it checks every machine in the file.

Changes: nothing, it only chooses a machine.

```
flynnos show --machine arcade
```

### flynnos --state-dir
<!-- gem: cli/flynnos --state-dir | 5035531f38c571d9 -->

Use: `--state-dir` DIR: where generations are kept (default: $FLYNNOS_STATE_DIR, else the user's state dir)

Chooses the folder where `flynnos` keeps its own history: the numbered generations, the `--try` marker, the lock that stops two changes at once, and the `saved` folder of copies of files it replaced. Without it, `flynnos` uses `$FLYNNOS_STATE_DIR`. Otherwise root uses `/var/lib/flynnos-config`, and anyone else uses `$XDG_STATE_HOME/flynnos/config` or `~/.local/state/flynnos/config`.

This is setup history, not data. It is separate from the data folder on purpose, so a rollback can never reach your records. Keep it where it is: if you point `flynnos` at a new empty folder, it has no history, and `rollback` and `--try` have nothing to go back to.

Changes: nothing, it only chooses a folder.

```
flynnos gen list --state-dir /var/lib/flynnos-config
```

## Commands

### flynnos version
<!-- gem: cli/flynnos version | d18fe109a2090c5b -->

Use: `flynnos version`

Prints the name and version of the program, like `flynnos 0.1.0`, so you can tell which build is installed.

Changes: nothing, it only prints.

```
flynnos version
```

### flynnos help
<!-- gem: cli/flynnos help | c81c1e4174ab4b22 -->

Use: `flynnos help`

Prints the list of commands with their options, and the options that choose the file, the machine and the state folder. Running `flynnos` with no command does the same. A command it does not know exits 2 and says `unknown command` with the words you typed.

Changes: nothing, it only prints.

```
flynnos help
```

## See also

- [flynnos check](../command/flynnos_check.md): look at the file and at what it would generate
- [flynnos apply](../command/flynnos_apply.md): change the machine, and go back
