---
id: flynnos.connectors
kind: settings
summary: The [connectors] part of flynnos.toml: how the terminal Portal on your Mac reaches the FlynnOS server
spec_hash: 82eb84b8c821546b
---

# flynnos.connectors

The `[connectors]` part of `flynnos.toml` tells the terminal Portal (the `portal` program on your Mac) how to reach FlynnOS on the server. You touch it once, when you set up a Mac, or when the server's address or the key you use changes. If it is missing, the Portal starts and says on its load screen that no connector is set.

Today there is one connector, `[connectors.arcade]`. It starts a program whose standard input and output carry the Portal's conversation with FlynnOS, normally `ssh` to the server. It is only for the terminal Portal. The web Portal does not read it.

How to change any of these safely: edit `flynnos.toml`, run `flynnos check`, then `flynnos apply --dry-run` to see the lines that would change. Then run `flynnos apply --yes --why "reason"`. A change here is a RELOAD line: no restart is needed, you only reload the Portal. It goes into the `portal.toml` that `flynnos apply` writes beside `flynnos.toml`; the Portal reads that file when it is there, and `flynnos.toml` itself when it is not.

Danger: with `transport = "command"` the Portal runs the program you name on your own Mac, as you, every time it connects. Name only a program you trust.

## Example

```toml
[connectors.arcade]
host = "flynnos@server.example"
identity = "~/.ssh/flynnos-portal"
```

## Settings

### connectors
<!-- gem: config-key/flynnos.connectors | 31e4307b3d55170d -->

Value: table: [connectors.arcade], how PORTAL reaches ARCADE

The table that holds the connectors. It must be a table, and only `arcade` is read; any other name under it is ignored. An unknown key inside `[connectors.arcade]` is an error that names it, for example "unknown key `hots`".

```toml
[connectors.arcade]
host = "flynnos@server.example"
```

### connectors.arcade.transport
<!-- gem: config-key/flynnos.connectors.arcade.transport | f84eb5ad7719dcbd -->

Value: ssh (default) or command

How the Portal starts the link. The default is `ssh`: it runs `ssh` for you and you give `host`. With `command` you give the whole program yourself in `program` and `args`. Any other value is refused, and so is a key that belongs to the other kind: `program` or `args` with `ssh`, and `host`, `identity` or `ssh_args` with `command`.

```toml
[connectors.arcade]
transport = "ssh"
host = "flynnos@server.example"
```

### connectors.arcade.host
<!-- gem: config-key/flynnos.connectors.arcade.host | 666707b3b817ea18 -->

Value: ssh destination: user@host or an alias

Where `ssh` connects: `user@host`, or a `Host` alias from your own `~/.ssh/config`. Required with the `ssh` transport. A value that is empty, starts with `-` or holds a space is refused, and the host always comes after `--` so `ssh` can never read it as an option. The Portal runs `ssh` with these fixed options: no terminal (`-T`), no password prompts (`BatchMode=yes`), an 8 second connect timeout, a keep-alive every 10 seconds (it drops after 3 missed), and all port, agent and X11 forwarding switched off. So the key must work without a passphrase prompt, for example from the ssh agent.

```toml
[connectors.arcade]
host = "flynnos@server.example"
```

### connectors.arcade.identity
<!-- gem: config-key/flynnos.connectors.arcade.identity | ea445b3dc1a51f82 -->

Value: optional key file name, never a secret

The private key file `ssh` should use, as a path such as `~/.ssh/flynnos-portal`. A leading `~/` becomes your home folder. With it set, `ssh` uses that key only (`IdentitiesOnly=yes`). It is a path, never the key itself: a value that looks like a key or a token is refused by `flynnos check`. Optional, and only with the `ssh` transport. Leave it out to let your ssh config and agent choose.

```toml
[connectors.arcade]
host = "flynnos@server.example"
identity = "~/.ssh/flynnos-portal"
```

### connectors.arcade.ssh_args
<!-- gem: config-key/flynnos.connectors.arcade.ssh_args | ba32721e8558a5fb -->

Value: optional list of extra ssh arguments

Extra words handed to `ssh`, placed after the fixed options and before the host. A list of strings. Optional, and only with the `ssh` transport. Use it for a port or a jump host that your ssh config does not already cover.

```toml
[connectors.arcade]
host = "flynnos@server.example"
ssh_args = ["-p", "2222"]
```

### connectors.arcade.program
<!-- gem: config-key/flynnos.connectors.arcade.program | 3ee185793caab2ca -->

Value: transport command: the program to run

The program to run when `transport = "command"`. Required there, and refused with `ssh`. The Portal starts it and talks to it over standard input and output. Danger: it runs on your Mac as you.

```toml
[connectors.arcade]
transport = "command"
program = "/usr/local/bin/flynnos-mcp"
args = ["--read-only", "true"]
```

### connectors.arcade.args
<!-- gem: config-key/flynnos.connectors.arcade.args | e31cf579954d6d8a -->

Value: transport command: its arguments

The arguments for `program`, as a list of strings. Optional, and only with `transport = "command"`. With no list the program gets no arguments.

```toml
[connectors.arcade]
transport = "command"
program = "/usr/local/bin/flynnos-mcp"
args = ["--read-only", "true"]
```

## See also

- [flynnos](../settings/flynnos.md): the file these settings live in, and how machines and changes work
- [flynnosd.ssh](../settings/flynnosd.ssh.md): the SSH side of the server
