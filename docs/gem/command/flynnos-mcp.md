---
id: flynnos-mcp
kind: command
summary: The program AI agents talk to FlynnOS through, and what each of its options does
spec_hash: de4e24142ea51d5a
---

# flynnos-mcp

`flynnos-mcp` is the program that lets an AI agent read and write FlynnOS. It speaks MCP, the standard way agents use tools. An agent's app starts it, usually over SSH on ARCADE, and it answers the tools on the [tool pages](../mcp-tool/brief.md). You almost never run it by hand. You touch its options when you add a door for a new agent or key: the `command="..."` part of a line in ARCADE's `authorized_keys` is a `flynnos-mcp` command, and [flynnos bridge keyline](../command/flynnos_bridge.md) prints that line for you.

Out of the box it talks over stdio, to one client. With `--data FILE` it becomes a client of the one shared ledger service for that file, and starts that service itself if none is running. Without `--data` the ledger is in memory and is gone when it stops. `--http` serves over the network instead. A bad flag or value stops it before it listens, and it prints why and exits 2.

Some options matter for safety, so read these first. `--read-only` and `--allow-tools` narrow what a connection may do. `--http` with a non-loopback address opens the ledger to the network, so it needs a token and host names, and it has no encryption of its own: put a TLS front in front of it. A narrow door holds only while its key line starts with `restrict`.

Four options can also come from the environment: `FLYNNOS_AGENT`, `FLYNNOS_SESSION`, `FLYNNOS_READ_ONLY` and `FLYNNOS_TIME_ZONE`. A flag overrides its variable.

## Options

### --data
<!-- gem: cli/flynnos-mcp --data | 65c0b95237792ff8 -->

Use: `--data` FILE: the ledger file; with --hub it is the shared service's

The ledger file this server works on, such as `/var/lib/flynnos/disc.seg`.

Without it the ledger is in memory and everything is lost when the program stops: fine for trying things out, nothing else. With stdio, the program does not open the file itself: it connects to the shared ledger service for that file, so many windows and agents can use one ledger at once, and it starts the service (`--hub`) if none runs. If `flynnosd` serves that data folder, that service is the one it waits for. With `--http`, the program owns the ledger directly and takes a lock, and it refuses to start while another `flynnos-mcp` or `flynnosd` holds it: stop that one first.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --agent desk-a
```

### --agent
<!-- gem: cli/flynnos-mcp --agent | 1b0c0d4cc563b48c -->

Use: `--agent` NAME: the agent name writes are stamped with

The name this connection writes under. Every change it makes is stamped with it, so the history shows who did what.

It is 1 to 48 letters, digits, `.`, `_` or `-`. The names `flynn` and anything starting `remote-`, `remote_` or `remote.` are reserved and refused. It cannot be combined with `--human`. It can also come from `FLYNNOS_AGENT`. In a key line it is set in the forced command, so an agent cannot pick another name.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --agent periscope
```

### --human
<!-- gem: cli/flynnos-mcp --human | 068e294b005fa63c -->

Use: `--human` flynn: this connection is the owner as a person: writes are stamped flynn with role human, never owner

Says this connection is Flynn himself, using a trusted app, so what it writes is marked as a person's work and not an agent's.

The only value is `flynn`. Every write is stamped `flynn` with the role `human`, so the ledger and `history` tell it apart from every agent, and create, edit, close, comment and capture work without Touch ID. It is not the owner: owner-only powers, such as answering a question or releasing someone else's claim, are refused as for an agent. They still need an owner proof, which never travels over MCP.

Only the command line can set it, so give it only in the forced command of the key you trust. It cannot be combined with `--agent`, `--http` or `--hub`, and `FLYNNOS_AGENT` cannot make a human. The name `flynn` is refused as an `--agent` name. Limit: the shared service trusts its local socket to say who a client is, so anyone who can already run code as the service user could start `flynnos-mcp --human flynn` and write as him. They can never become the owner.

```
restrict,command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --human flynn --read-only false" ssh-ed25519 AAAA... flynn
```

### --session
<!-- gem: cli/flynnos-mcp --session | 2d286f6a2f368001 -->

Use: `--session` LABEL: the session label of this connection

A label for this connection, written next to the agent name on what it does, so two windows of one agent stay apart.

It is 1 to 48 letters, digits, `.`, `_` or `-`, and can come from `FLYNNOS_SESSION`. With stdio and `--data`, when you give none, each start makes its own, `stdio-` and the process number. In other modes the default is `stdio`.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --agent desk-a --session morning-review
```

### --read-only
<!-- gem: cli/flynnos-mcp --read-only | bb1d7cdcd9afe9aa -->

Use: `--read-only` true|false: refuse every write tool

Takes `true` or `false` (also `1`, `yes`, `on` and `0`, `no`, `off`). With `true` every tool that writes is refused and the connection can only look.

The default is `false`, so writes are allowed. It can come from `FLYNNOS_READ_ONLY`. Use `true` in the key line of any door that should not change anything. A narrow door never widens it: `--read-only true` still refuses every write.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --agent viewer --read-only true
```

### --allow-tools
<!-- gem: cli/flynnos-mcp --allow-tools | 9ac424a183e54ff2 -->

Use: `--allow-tools` LIST: a narrow door: only these tools (comma-separated) for this connection; others are refused not_permitted and logged

Makes a narrow door: this connection may call only the tools in the list (comma separated). Use it in the forced command of an SSH key a service uses, so a stolen key can do its one job and nothing else.

**Always start the key line with `restrict`.** The list rides on the forced command, so it holds only while the key cannot reach the ledger service some other way. Without `restrict`, a stolen key could forward a connection to the service's socket and leave the list out. `restrict` turns off port and socket forwarding, the shell and the rest, and `from="..."` limits where the key can sign in from. `flynnos bridge doctor` warns about a narrow key's line that lacks `restrict`.

- A tool not on the list is refused with `not_permitted` and a message that says what the door allows. It is refused before any handler runs, nothing is written, and the refusal is logged (the tool, the agent and the code, never the arguments).
- `tools/list` shows only the allowed tools. Reading stored files and page views needs `get`; the orientation card needs `brief`.
- `apply` with `release_after` needs `release` on the list.
- With `plan` or `apply` on the list, [--allow-ops](../command/flynnos-mcp.md) is required, and `--allow-ops` is refused without one of them.
- Every name must be a real tool, or the program does not start, so a typo fails loudly. Give the flag once.
- The list belongs to this one connection and travels to the shared service in its hello. If a service is too old to confirm it, the client refuses to run, so a narrow door never quietly opens wide. It cannot be used with `--hub`.

```
restrict,from="192.0.2.10",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent copy-notify --read-only false --allow-tools brief,comment" ssh-ed25519 AAAA... flynnos-copy-notify
```

### --allow-ops
<!-- gem: cli/flynnos-mcp --allow-ops | 9b149f48b1b97887 -->

Use: `--allow-ops` LIST: with plan or apply in --allow-tools: the only op kinds their ops may carry (comma-separated); apply takes only this connection's own plans

With `plan` or `apply` in `--allow-tools`, this lists the only kinds of change those calls may carry (comma separated, such as `link` or `link,comment`).

- Each op in a call must be on the list, and so must the op inside a `for_each`. Data inside an op, such as a link's `meta`, is never read as an op. Otherwise the call is refused with `not_permitted`, nothing is written, and the refusal is logged. A door that is allowed `link` can never `close`, `update`, `move` or `void`.
- `apply` with a `plan_id` takes only a plan this same connection made with `plan`. A plan from another agent cannot be pushed through the door. After a conflict, plan again.
- Inline `apply` ops with no plan are checked the same way.
- Be careful before you list `undo`: it can reverse a change made earlier under the same agent name, not only this door's own.
- Every name must be a known op kind. Give the flag once. It is refused without `plan` or `apply` in `--allow-tools`.
- `create`, `update`, `reopen`, `close` and `void` can each be narrowed further with `--limit`; without it they are as wide as the kind of change itself.

```
restrict,from="192.0.2.10",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent periscope --read-only false --allow-tools brief,find,get,comment,plan,apply --allow-ops link,update,create,reopen --limit create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent --limit reopen:tag=periscope:by=periscope --limit update:fields=status+waiting_on+prs" ssh-ed25519 AAAA... flynnos-periscope
```

### --limit
<!-- gem: cli/flynnos-mcp --limit | 56bae6e92e8091f3 -->

Use: `--limit` OP:name=value:...: with that op in --allow-ops, narrow it: create (kind, category, fields), update (fields), reopen, close, void (kind, tag, by of the one item acted on); repeatable, one per op; anything else is refused not_permitted

Makes an op in `--allow-ops` narrow instead of wide. This is the one place the syntax is written down. Give the flag once for each op; an op with no `--limit` is as wide as it always was.

- `create:kind=K:category=C:fields=F+G`: a `create` may make only kind `K` in category `C`, and may carry only `op`, `kind`, `category` and the listed fields. Anything else, such as `status`, `fields` or `claim`, is refused.
- `update:fields=F+G`: an `update` must name one item by `id` and may `set` only the listed fields (besides `expected_version` and `note`).
- `reopen`, `close` and `void` (and `update`) may also say what the one item acted on must be: `kind=K`, `tag=T`, `by=A` (it carries the tag; it was created by agent `A`). The server looks the item up itself. A `where` selection, a missing or voided item, or one that does not match is refused.
- A refusal is `not_permitted`: nothing is written, and the refusal is logged. Values use letters, digits and `. _ -`; lists are joined with `+`. The op must be in `--allow-ops`.

```
--allow-tools brief,find,plan,apply --allow-ops create,reopen --limit create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent --limit reopen:tag=periscope:by=periscope
--allow-tools get,plan,apply --allow-ops close --limit close:kind=question:by=updater
```

### --shortcut
<!-- gem: cli/flynnos-mcp --shortcut | e3d00a9f3bc18552 -->

Use: `--shortcut` card|capture: an iPhone Shortcut's door: one fixed verb, a narrow door set by the verb (card prints the signed card; capture files one line of text); not MCP on the wire

Makes an iPhone Shortcut's door. A Shortcut runs one fixed command over SSH, and its key is pinned to one verb: `card` or `capture`. Each verb gets its own key, its own agent name and its own narrow door.

```
restrict,from="198.51.100.0/24",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent phone-card --shortcut card" ssh-ed25519 AAAA... phone-card
restrict,from="198.51.100.0/24",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent phone-capture --shortcut capture" ssh-ed25519 BBBB... phone-capture
```

- `card` prints the signed orientation card as one line and nothing else. The connection is read-only and its door allows only `brief`. The Shortcut hands the line to Claude.
- `capture` reads one line of plain text from the Shortcut (at most 80 characters; at most 322 bytes are read), files it as one capture under its own agent name, and prints the new id and nothing else. Its door allows only `apply` with the op `capture`. A second line, control or direction characters, text that is not UTF-8, an empty line or too much input is refused: nothing is filed. Sending the same line again on the same UTC day files it once and prints the same id; the same words on another day are a new capture.
- The verb comes from the forced command. The program looks at `SSH_ORIGINAL_COMMAND` only to check it: empty or exactly the verb passes, anything else is refused before the ledger is touched. It is never run.
- It needs `--data` and `--agent NAME` (not `--human`). `--http`, `--hub`, `--allow-tools`, `--blobs` and the other options are refused; `--session`, `--time-zone` and `--read-only` are accepted. Give it once.
- Pin each key to its agent under `[service.sextant.ssh_keys]` in `flynnos.toml` and apply it, and start the line with `restrict`.

Exit codes: 0 done; 2 refused before anything was connected (bad input, or a verb this key does not run); 1 the service could not do it. It gives up after 30 seconds.

### --time-zone
<!-- gem: cli/flynnos-mcp --time-zone | 16efa453d6885066 -->

Use: `--time-zone` IANA_NAME: the home time zone dates are shown in

The time zone dates are shown in, as an IANA name such as `America/Phoenix`, which is also the default.

It only changes how dates are written for people. Stored times are always UTC. It can come from `FLYNNOS_TIME_ZONE`. A name it does not know stops the program with a message that suggests `America/Phoenix`.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --agent desk-a --time-zone America/Denver
```

### --http
<!-- gem: cli/flynnos-mcp --http | 2b5a8dd7571abb41 -->

Use: `--http` ADDR: serve Streamable HTTP on a loopback address instead of stdio

Serves MCP over HTTP at `/mcp` on an address and port, instead of over stdio.

On start it prints one line of JSON with the address and whether it is read-only, and it stops on Ctrl-C. A loopback address, such as `127.0.0.1:8787`, needs nothing else. Any other address is refused unless you also give `--http-token-env` and `--allowed-host`. There is no TLS: anything not on loopback travels in clear text, so put a TLS front in front of it. A page in a browser may call it only if its origin is allowed (see `--allowed-origin`). It owns the ledger directly with `--data`, and without `--data` the ledger is in memory.

```
flynnos-mcp --http 127.0.0.1:8787 --data ./disc.seg --read-only true
```

### --http-token-env
<!-- gem: cli/flynnos-mcp --http-token-env | f8c285758f2aae82 -->

Use: `--http-token-env` VAR: the environment variable holding the HTTP bearer token

For `--http`: the name of an environment variable that holds the bearer token. Every request must send `Authorization: Bearer TOKEN`, and one without it gets 401.

You give the variable's name, not the token, so the secret does not show in the process list. If the variable is not set the program refuses to start. A non-loopback `--http` address needs it. It does nothing without `--http`.

```
FLYNNOS_HTTP_TOKEN=made-up-token flynnos-mcp --http 127.0.0.1:8787 --http-token-env FLYNNOS_HTTP_TOKEN
```

### --allowed-host
<!-- gem: cli/flynnos-mcp --allowed-host | b1e68e260e311f16 -->

Use: `--allowed-host` HOST: an extra Host header accepted over HTTP (repeatable)

For `--http`: a name a client may put in its `Host` header. Repeat it for more. A request with any other `Host` is refused.

Once you give one, the list is exactly the names you gave: the usual loopback names (`localhost`, `127.0.0.1`, `::1`) are no longer accepted unless you list them too. A name alone matches any port; `name:port` matches that port only. A non-loopback `--http` address needs at least one. It does nothing without `--http`.

```
flynnos-mcp --http 192.0.2.5:8787 --http-token-env FLYNNOS_HTTP_TOKEN --allowed-host arcade.example
```

### --allowed-origin
<!-- gem: cli/flynnos-mcp --allowed-origin | 4061ed026a5ef986 -->

Use: `--allowed-origin` ORIGIN: an extra Origin accepted over HTTP (repeatable)

For `--http`: a web page origin that may call the server from a browser. Repeat it for more. A request that carries an `Origin` header must match one; one with none, such as a program, passes.

Without any, only pages from `localhost`, `127.0.0.1` and `[::1]` (any port) are allowed. Once you give one, the list is exactly what you gave, so list the loopback ones too if you still need them. Write the whole origin with its scheme, such as `https://app.example`, and `:*` for any port.

```
flynnos-mcp --http 127.0.0.1:8787 --allowed-origin https://app.example
```

### --hub
<!-- gem: cli/flynnos-mcp --hub | 0d34f556c869f45f -->

Use: `--hub` | run as the shared ledger service for --data

Runs the shared ledger service for `--data`: the one process that owns the ledger file while many `flynnos-mcp` clients connect to it.

You normally never type it: a stdio client with `--data` starts it when none is running. It needs `--data`, cannot be used with `--http` or `--allow-tools`, and refuses to start if another process holds the ledger. If `flynnosd` serves that data folder, it waits for `flynnosd` instead. It shuts down by itself when no client has been connected for `--hub-idle` seconds. Each client keeps its own agent name, read-only setting and narrow door, which travel in its hello.

```
flynnos-mcp --hub --data /var/lib/flynnos/disc.seg
```

### --hub-idle
<!-- gem: cli/flynnos-mcp --hub-idle | b6747ad98fb15769 -->

Use: `--hub-idle` SECS: seconds the shared service stays up with no client

For the shared ledger service: how many seconds it stays up with no client. The default is 60.

When a client starts the service for you, it passes this value on. A short time frees the ledger sooner after the last window closes. A longer time saves the start-up the next time. It must be a whole number.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --agent desk-a --hub-idle 300
```

### --join
<!-- gem: cli/flynnos-mcp --join | af978319b1838e75 -->

Use: `--join` | only join a ledger service that is already running; never start one

For a client that must never be the one to start the shared ledger service. It needs `--data` and cannot be used with `--hub`, `--http` or `--shortcut`.

It looks for the running service for a moment (longer with `--join-wait`). If none answers, it says so in one line and exits with a failure. It creates no run folder, lock or log file, and it does not start anything. When the app closes its input, it exits. `gem` uses it to read Flynn's notes.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --read-only true --allow-tools get --join
```

### --join-wait
<!-- gem: cli/flynnos-mcp --join-wait | 0bada67126f7cbaa -->

Use: `--join-wait` SECS: with --join, how long to wait for a service that is away, at the start and in the middle; default 0, only a moment

For a long job, such as an import, that should outlive an update of FlynnOS. It needs `--join`. Give it a number of seconds, up to 86400 (a day); 900 (15 minutes) suits most long jobs. Without it, or with 0, a missing service is an error at once, which is right for anything a person waits for.

When the service is away, at the start or in the middle, it says so once on stderr and tries again with a short, growing pause. When the service is back it says that once, greets it again and carries on. The time limit starts anew each time the service goes away. At the limit it says in one line on stderr what happened and what to do, and exits with a failure; open calls get no answer. A service that refuses this client is not waited for.

A call whose answer was lost is sent again only if that cannot write twice: a read, or a write that carries an `idempotency_key`. Any other write gets the error `it is not known if it was written`, and the next call goes through as usual. A call cancelled while the service is away is never sent. The same goes for `apply` of a `plan_id` on a door with `--allow-tools`, which takes only plans of its own connection: plan again and apply under the same key. A plan made before the restart and not applied yet is gone; plan again.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --agent importer --join --join-wait 900
```

### --blobs
<!-- gem: cli/flynnos-mcp --blobs | f8c5efe0ab66be3c -->

Use: `--blobs` DIR: the blob store upload writes to; default blobs beside --data

Where `upload` keeps the bytes of uploaded files.

Without it the store is the `blobs` folder beside the `--data` file. A server with no `--data` and no `--blobs` has no blob store, and `upload` answers `not_supported`. The ledger records only each file's hash, size and type; the bytes live in the store, one file per hash, so the same file uploaded twice takes space once. With the shared service, the service that starts first uses the first client's `--blobs`.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --blobs /srv/flynnos/blobs
```

### --blob-quota
<!-- gem: cli/flynnos-mcp --blob-quota | 43363a0fe7a6e651 -->

Use: `--blob-quota` BYTES: the most bytes the blob store may hold; default 8 GiB

The most bytes the blob store may hold. An upload that would pass it is refused with `payload_too_large` and nothing is recorded.

The default is 8 GiB, sized for a small disk. Files are the one thing that can fill the disk the ledger lives on, so set it to what you can spare. It takes a whole number of bytes. With the shared service, the one that starts first uses the first client's quota.

```
flynnos-mcp --data /var/lib/flynnos/disc.seg --blob-quota 2147483648
```

### --upload-root
<!-- gem: cli/flynnos-mcp --upload-root | af22c70261ebe34d -->

Use: `--upload-root` DIR: a directory upload may read local files from (repeatable; stdio without --data only)

A folder that `upload` with a `path` may read local files from. Repeat it for more folders.

With none, uploading by path is refused (`not_permitted`) and only a file sent inline as base64, up to 1 MiB, works. For now it is accepted only on a plain stdio server without `--data`, `--http` or `--hub`, because the shared service cannot tie folders to each client and a remote caller must never read this machine's files. A root cannot be `/` or overlap the data or blob folder. A path must be absolute, under a root as written, with no `.` or `..`, and a regular file whose real path is still under a root: a link out of a root is refused. Every refusal gives the same answer, which does not repeat the path.

```
flynnos-mcp --blobs ~/flynnos-blobs --upload-root ~/Downloads
```

## See also

- [flynnos bridge](../command/flynnos_bridge.md): prints the key line that holds these options
- [brief](../mcp-tool/brief.md): the tool an agent calls first
