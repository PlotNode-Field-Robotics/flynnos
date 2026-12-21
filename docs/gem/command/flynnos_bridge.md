---
id: flynnos bridge
kind: command
summary: Check how a Claude app reaches FlynnOS over SSH, print a safe key line for ARCADE, and the wrapper that keeps the connection alive
spec_hash: 883444e2ab21c843
---

# flynnos bridge

The "bridge" is how a Claude app on the Mac talks to FlynnOS on ARCADE: one SSH connection per app, started by the app and ending in `flynnos-mcp` on ARCADE. This page has three things. `flynnos bridge doctor` checks that each app's connection is set up right, and says in plain words what is wrong. `flynnos bridge keyline` prints the line you add to ARCADE so a new key can sign in, with its limits already in it. `flynnos-bridge` is a small program that sits in front of an app's SSH line and starts it again after the Mac sleeps. You touch the doctor when an app lost FlynnOS, and the key line when you add an app, a worker or a Shortcut.

Neither `flynnos` command here changes any file, any key or the ledger. Keys are never printed: only paths, file modes, public fingerprints and the public key line you asked for. Add the printed line to `authorized_keys` by hand. A wrong line there can lock an app out or let a key do more than you meant, so read it before you paste it.

Each option of `keyline` and of `doctor` is a section below. Flags that any `flynnos` command takes are on the [flynnos](../command/flynnos.md) page.

## Commands

### flynnos bridge doctor
<!-- gem: cli/flynnos bridge doctor | e5f635834554704c -->

Use: `flynnos bridge doctor [--live]`

Looks at every Claude app on this Mac that has a `flynnos` server, and says what is wrong with how it reaches FlynnOS.

Changes: nothing, it only looks. With `--live` it also opens one real connection per app and closes it again.

It finds the apps by reading their config files: each Claude desktop copy (`Claude` and `Claude-...` folders under `~/Library/Application Support`) and Claude Code (`~/.claude.json`, at the top and in each project). If no app has a `flynnos` entry that is a failure. A config file that is not valid JSON is a failure too, because the app cannot read it either. A `flynnos-bridge -- ssh ...` entry is checked through to its ssh line.

For each entry it checks:

- The ssh line has `BatchMode=yes` and `IdentitiesOnly=yes`. Without them it fails: a password prompt would hang the app, and ssh might offer another key and sign in as the wrong app. A missing `ServerAliveInterval` is a warning.
- It signs in as the user `flynnos`, and the host is already in `known_hosts`. If the line says `StrictHostKeyChecking=no` or `accept-new`, an unknown host is only a warning.
- There is a `-i` key, the key file exists, is a plain file, and only you can read it (mode 600). The `.pub` beside it gives the fingerprint, which it prints so you can list it under `[sextant.ssh_keys]`.
- No two apps use the same key. One key per app is how ARCADE tells the apps apart.
- The entry is wrapped by `flynnos-bridge`. If it is not, that is a warning: after sleep the app needs a restart.
- An entry that does not run `ssh` (a local door) is a warning, and the ssh checks are skipped for it.

If you run it as the service user on ARCADE, it also reads that user's `~/.ssh/authorized_keys`. It warns when:

- a narrow door (a forced command with `--allow-tools`, or a Shortcut's `--shortcut`) has no `restrict`, or has `port-forwarding` after the last `restrict`. Either way the key could forward a connection to the ledger socket and skip its list;
- a line that FlynnOS manages (its command runs `flynnos-mcp`, or its key is under `[sextant.ssh_keys]`) has no `from=`, or a `from=` pattern outside `[ssh] allowed_from`;
- a worker key (one with an end date under `[sextant.ssh_expires]` or an `expiry-time=` on its line) is past its date, ends within 14 days, or has a line without the `expiry-time` the config asks for, or a different one.

Those limits come from the generated `flynnosd.toml` (`--flynnosd-target FILE`, else the default place). If it cannot be read, the doctor prints one warning that the limits were NOT checked, and why. A warning names the line number and the agent, never the key.

Each finding is one line: `ok`, `warn` or `FAIL`, the app, the check and the detail, and the last line counts problems and warnings. It exits 1 if any check failed and 0 otherwise (warnings do not count). Without `HOME` set it exits 2.

```
flynnos bridge doctor
flynnos bridge doctor --live
```

### flynnos bridge keyline
<!-- gem: cli/flynnos bridge keyline | 173f45364e661fb9 -->

Use: `flynnos bridge keyline DOOR PUBKEY-FILE [--from LIST] [--expires YYYY-MM-DD] [--worker] [--no-limits] [--read-only true|false] [--allow-tools LIST] [--allow-ops LIST] [--limit OP:name=value:...]... [--exe PATH] [--data FILE]`

Prints the whole `authorized_keys` line for one door and one public key, with the safety options already on it.

Changes: nothing, it only prints. It never edits `authorized_keys`, and it refuses a private key.

`DOOR` is the agent name the key signs in as (letters, digits, `.`, `_`, `-`, up to 48; `flynn` makes the human door `--human flynn`; names starting `remote-`, `remote_` or `remote.` are reserved). `PUBKEY-FILE` is the `.pub` file: exactly one key line, comments and blank lines ignored, and the key type must match the key inside it.

The line looks like this:

```
restrict,from="192.0.2.0/24",expiry-time="20270131",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent runner" ssh-ed25519 AAAA... flynnos-runner
```

- `restrict` turns off forwarding, terminals and the rest.
- `from=` is all of `[ssh] allowed_from`, unless `--from` narrows it. With no list and no `--from` it refuses.
- `expiry-time=` is there when the door has an end date (`--expires`, or `[sextant.ssh_expires]` for that door).
- The forced command names the agent, plus `--read-only`, `--allow-tools`, `--allow-ops` and each `--limit` when you gave them. A `--limit` is checked by the same parser the door itself uses, so a limit on an op that is not in `--allow-ops` is refused.

The line goes to standard output. Notes go to standard error, each starting with `#`: the key's fingerprint to list under `[sextant.ssh_keys]` (change that with `flynnos apply`), a warning if that list already pins a different key for the door, and a reminder to add the line by hand. The limits are read from the generated `flynnosd.toml` (`--flynnosd-target FILE`, else the default place). If that cannot be read it refuses, and tells you to fix it or use `--no-limits`.

It refuses with exit 1 for a bad door name, a private key, a key file with no key or more than one, a `--from` outside `allowed_from`, a worker key with no end date, or a value with a character the shell could misuse. A missing key file, a missing `DOOR` or file argument, or a bad `--read-only` exits 2.

This is hygiene and attribution, not a wall: anyone with root on ARCADE can still edit `authorized_keys`.

```
flynnos bridge keyline desk-a ~/.ssh/desk-a.pub
flynnos bridge keyline runner ./runner.pub --worker --expires 2027-01-31 --read-only false --allow-tools brief,comment
```

### flynnos-bridge
<!-- gem: cli/flynnos-bridge | 59e91125f95b0fa3 -->

Use: `flynnos-bridge [--upload-root DIR]... [--] COMMAND [ARGS...]`

Runs an app's SSH line for it and starts it again whenever it drops, so the app keeps FlynnOS after the Mac sleeps or the network changes.

Changes: nothing on disk. It runs the command you give it, and passes the app's messages through.

You do not type it. Put it in front of the SSH line in the app's config, as `command` and `args`:

```json
"flynnos": {"command": "/usr/local/bin/flynnos-bridge",
            "args": ["--", "/usr/bin/ssh", "-T", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
                     "-i", "~/.ssh/desk-a", "-o", "ServerAliveInterval=15", "flynnos@arcade.example"]}
```

When ssh ends, the bridge starts it again, waiting 1 second and then longer, up to 30 seconds. A new connection that stays up for 10 seconds starts the wait over. It replays the app's own start-up messages, so the app never sees the restart and needs no relaunch.

- A call that was running when the line dropped gets an answer that says so: call it again. A write may or may not have landed, so read before you retry it.
- While ARCADE cannot be reached, `brief` returns the last signed card it saw, marked `offline` and `snapshot` with its age, and warns you not to write. Every other call says FlynnOS is not reachable right now and to try again shortly.
- A connection that stays open but stops answering is left to ssh. Keep `ServerAliveInterval` in the line.

With `--upload-root DIR` (repeatable, before `--`), an app's [upload](../mcp-tool/upload.md) may name a local file as `{"path": "/abs/file"}`. The bridge reads it and sends it to FlynnOS as base64 with its file name, so the file's bytes never pass through the model. Only a regular file whose real path is under one of the roots is read, at most 1 MiB. Any other path is answered by the bridge itself with one plain refusal that says nothing about what is there, and nothing is sent. The bridge opens the file without following a link at its end and without waiting on a pipe, then checks that the open file is the same one it checked and is still under the root, so a file or folder swapped in the moment between gets the same refusal. Pick a narrow upload root, such as one folder kept for uploads, never your home folder: anything inside a root can be sent, and anyone who can write there can place a file for an app to send. Without `--upload-root` the bridge reads no files. A root must be an absolute directory and not `/`; a bad root stops the bridge with exit 2.

With no command, or `-h` or `--help`, it prints its usage and exits 2.

## Options

### --from
<!-- gem: cli/flynnos --from | 5d4d01fab0276ba3 -->

Use: `--from` LIST: bridge keyline, comma-separated addresses, CIDR blocks or host patterns for from= (default: all of [ssh] allowed_from; each must be inside it)

For `keyline`: the places the key may sign in from, comma separated: addresses, CIDR blocks or host-name patterns. They become the line's `from="..."`.

Without it, all of `[ssh] allowed_from` is used. Each one you give must sit inside that list. OpenSSH enforces `from=` itself, so a stolen key works only from those places.

```
flynnos bridge keyline desk-a ./desk-a.pub --from 192.0.2.0/24
flynnos bridge keyline desk-a ./desk-a.pub --from 192.0.2.10,203.0.113.0/24
```

### --expires
<!-- gem: cli/flynnos --expires | 827d549ad9a3013b -->

Use: `--expires` DATE: bridge keyline, YYYY-MM-DD the key stops working (default: [sextant.ssh_expires] for that door)

For `keyline`: the day, as `YYYY-MM-DD`, from which the key is no longer accepted.

It becomes `expiry-time="YYYYMMDD"`, which sshd enforces itself: the key is refused from the start of that day in ARCADE's time zone. Without it, the day comes from `[sextant.ssh_expires]` for that door, if there is one. Put the same day in `[sextant.ssh_expires]` too, so the doctor can tell when the line and the config disagree. A date that is not a real `YYYY-MM-DD` day is refused.

```
flynnos bridge keyline runner ./runner.pub --worker --expires 2027-01-31
```

### --worker
<!-- gem: cli/flynnos --worker | 0ba566f1a34f796d -->

Use: `--worker`: bridge keyline, a worker key: refused unless it has an end date

For `keyline`: says the key is a worker key, one that must end. The command refuses to print a line unless it has an end date, from `--expires` or from `[sextant.ssh_expires]` for that door.

Worker keys are the ones most likely to be forgotten on a box, so this makes them lapse by themselves.

```
flynnos bridge keyline runner ./runner.pub --worker --expires 2027-01-31
```

### --no-limits
<!-- gem: cli/flynnos --no-limits | 88a52487a49041ac -->

Use: `--no-limits`: bridge keyline, do not read the service config: --from is then required (and --expires for a worker key); without it, an unreadable flynnosd.toml makes the command refuse

For `keyline`: do not read the generated `flynnosd.toml` at all.

Without this flag the command refuses if that file cannot be read or parsed, so a missing config never turns into a quiet default. With it, there is no `[ssh] allowed_from` to fall back on and nothing to check `--from` against, so `--from` is required, and so is an end date for a `--worker` key. Use it only when you must, and check the limits yourself.

```
flynnos bridge keyline desk-a ./desk-a.pub --no-limits --from 192.0.2.0/24
```

### --read-only
<!-- gem: cli/flynnos --read-only | 0ecc3b7f92593392 -->

Use: `--read-only` true|false: bridge keyline, the door's --read-only in the forced command

For `keyline`: `true` or `false`, written as `--read-only` in the line's forced command. Any other value exits 2.

Without it the forced command has no `--read-only`, and `flynnos-mcp` uses its own default, which is to allow writes. Use `true` for a door that should only look.

```
flynnos bridge keyline copy ./copy.pub --read-only true
```

### --allow-tools
<!-- gem: cli/flynnos --allow-tools | eaf2d021ecbc766e -->

Use: `--allow-tools` LIST: bridge keyline, make a narrow door (flynnos-mcp --allow-tools)

For `keyline`: makes a narrow door. The list of tools is passed on as `--allow-tools` in the forced command, and that connection can then call only those tools. The line still starts with `restrict`, which the narrow door needs.

A leaked key of a narrow door can do only what its list allows. The list may hold only letters, digits and `. _ , / : -`, because sshd runs the command through a shell. See [--allow-tools](../command/flynnos-mcp.md) of `flynnos-mcp` for what the door does.

```
flynnos bridge keyline copy-notify ./notify.pub --read-only false --allow-tools brief,comment
```

### --allow-ops
<!-- gem: cli/flynnos --allow-ops | 012213bbb72a1476 -->

Use: `--allow-ops` LIST: bridge keyline, with --allow-tools, the op kinds plan and apply may carry

For `keyline`: with `--allow-tools`, the kinds of change that `plan` and `apply` may carry through this door. It is passed on as `--allow-ops` in the forced command. It is refused without `--allow-tools`.

Same safe characters as `--allow-tools`. The generator only writes it into the line; `flynnos-mcp` is what enforces it.

```
flynnos bridge keyline desk-b ./desk-b.pub --allow-tools get,plan,apply --allow-ops link
```

### --limit
<!-- gem: cli/flynnos --limit | 8c36e22699b170d7 -->

Use: `--limit` OP:name=value:...: bridge keyline, with that op in --allow-ops, narrow it (repeat for more ops): create (kind, category, fields), update (fields), reopen, close, void (kind, tag, by of the one item acted on)

For `keyline`: each value is passed on as `--limit` in the forced command, after the same parser as `flynnos-mcp` has checked it against `--allow-tools` and `--allow-ops`. The syntax is written down once, under `--limit` in the `flynnos-mcp` page. Letters, digits and `. _ , / : - + =` only.

```
flynnos bridge keyline periscope ./p.pub --allow-tools brief,find,plan,apply --allow-ops create,reopen --limit create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent --limit reopen:tag=periscope:by=periscope
```

### --exe
<!-- gem: cli/flynnos --exe | 06b57b091ea8764d -->

Use: `--exe` PATH: bridge keyline, the flynnos-mcp program in the forced command (default /usr/local/bin/flynnos-mcp)

For `keyline`: the `flynnos-mcp` program named in the forced command. The default is `/usr/local/bin/flynnos-mcp`.

The install path differs between machines, and the line must name the real one. It may hold only letters, digits and `. _ , / : -`.

```
flynnos bridge keyline desk-a ./desk-a.pub --exe /opt/flynnos/bin/flynnos-mcp
```

### --data
<!-- gem: cli/flynnos --data | c1672dac3d222308 -->

Use: `--data` FILE: bridge keyline, the ledger file in the forced command (default /var/lib/flynnos/disc.seg)

For `keyline`: the ledger file named in the forced command, as `flynnos-mcp --data FILE`. The default is `/var/lib/flynnos/disc.seg`.

Same safe characters as `--exe`. Give the real path of the ledger on ARCADE.

```
flynnos bridge keyline desk-a ./desk-a.pub --data /srv/flynnos/disc.seg
```

### --live
<!-- gem: cli/flynnos --live | 6892d41c8002037e -->

Use: `--live`: bridge doctor, also start each app's line once and wait for its first reply

For `doctor`: besides reading each app's settings, start each app's connection line once, send one hello, and wait up to 20 seconds for a reply.

Without `--live` the doctor only reads files and never connects. With it you learn whether ARCADE really accepts the key, which no file check can prove. The connection is then stopped. It starts the entry's exact command, so an entry that is wrapped by `flynnos-bridge` is started through the bridge. A failure says why in plain words: key not accepted, host key unknown or changed, name does not resolve, ARCADE not answering, or a forced command that did not speak MCP.

```
flynnos bridge doctor --live
```

## See also

- [flynnos-mcp](../command/flynnos-mcp.md): the program the forced command runs, and what each option of a door does
- [brief](../mcp-tool/brief.md): what the offline snapshot stands in for
