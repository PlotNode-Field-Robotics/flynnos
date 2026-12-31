---
id: flynnos
kind: command
summary: The command that keeps one file, flynnos.toml, as the source of every FlynnOS setting file, and the options shared by all its commands
spec_hash: 843355c5a7960595
---

# flynnos

`flynnos` is the command you use to change FlynnOS settings in a safe way. You write your settings once, in one file called `flynnos.toml`. `flynnos` turns that file into the real setting file for each machine (`flynnosd.toml` for the service), shows you what would change, writes the file, and remembers every version so you can go back.

You touch it every time you change a setting, and when a change goes wrong. The usual round is: edit `flynnos.toml`, run [flynnos check](../command/flynnos_check.md), run `flynnos apply --dry-run` to see the change, then [flynnos apply](../command/flynnos_apply.md). The other `flynnos` commands are on those two pages and, for `bridge` and `migrate`, on their own pages.

This page holds the options every command shares (which file, which machine, where the history lives) and the commands that only tell you about the program or show this manual: `version`, `help` and `gem`.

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

Prints the list of commands with their options, and the options that choose the file, the machine and the state folder. Running `flynnos` with no command does the same, and so does `--help` or `-h`, also after a command: the command is then not run. A command it does not know exits 2 and says `unknown command` with the words you typed.

Changes: nothing, it only prints.

```
flynnos help
```

### flynnos gem
<!-- gem: cli/flynnos gem | 9b92498a539bbb8e -->

Use: `flynnos gem [NAME [PART]] | gem find WORDS | gem list [SECTION]`

Reads this manual in the terminal, like the old man pages. It shows the same pages as the Portal, taken from the program itself, so it works with no network, no service and no `flynnos.toml`. On ARCADE the short name `gem` does the same: a link named `gem` that points at `flynnos`.

- `flynnos gem` shows the front page, with the four sections and how many pages each holds.
- `flynnos gem NAME` shows one page. The name can be the page name, such as `bug`, or an older name, such as `status/bug.fixing`, a setting such as `flynnosd.ha_read`, or a command such as `flynnosd owner show`. A name that fits more than one page lists them and exits 1. A name that fits none suggests the closest ones and exits 1. When a name or a part matched only loosely, one line on the error output says which page or part is shown.
- `flynnos gem NAME PART` opens the page at one part of it, for example `flynnos gem bug fixing`.
- `flynnos gem find WORDS` searches every page. For each hit it shows the page, the part and the line found.
- `flynnos gem list SECTION` lists the pages of one section: `screens`, `records`, `terminal` or `agents`. Without a section it lists them all.

On a terminal the page is shown with `less`, which takes over the terminal and is started with fixed options and no shell: `q` quits, `/` searches. If `less` is not there, is not GNU `less`, or the output is a pipe or a file, the page is printed as plain text with no colour and no escape codes. Colour is used only on a terminal, and `NO_COLOR` and `TERM=dumb` turn it off. The text is at most 80 columns wide, or the width of a narrower terminal. Code lines are never wrapped or cut, so they can be copied. `$PAGER` is not used.

Flynn's own notes show at the end of a page, under `YOUR NOTES`, and his favourites on the front page, under `Favourites`. They are read-only: you make them in the Portal. The pages always open first and never wait for the notes. Only `gem NAME` and the front page look for notes; `gem list`, `gem find` and a name that fits no page never do. To read them, `flynnos gem` runs one fixed command with no shell: `/usr/bin/sudo -n -u flynnos /usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --read-only true --allow-tools get --join`. It can only read, and `--join` means it only joins the running service and never starts one. It needs the account to run it without a password (`sudo -n` never asks), and it is tried only where both programs belong to root, so on a Mac or any other machine nothing is started and nothing is said. Nothing you type goes into that command. An account without the sudo right shows the page without notes, but each try leaves a line in the system log. The command has one second in all, then it is told to stop and the page goes on without waiting for it. If it is there but does not answer in time (an older server that does not know `--join` also counts), the page ends with the line `Your notes could not be read (FlynnOS did not answer)`. With no notes, nothing is added. The text of a note is cleaned of escape codes like the rest of the page.

On a Mac the name `gem` already belongs to Ruby, so there is no link. From the Mac use `ssh -t arcade gem bug`.

Changes: nothing, it only shows pages and reads Flynn's notes.

```
flynnos gem bug fixing
```

## See also

- [flynnos check](../command/flynnos_check.md): look at the file and at what it would generate
- [flynnos apply](../command/flynnos_apply.md): change the machine, and go back
