---
id: flynnosd.remote
kind: settings
summary: The [remote] part of the service settings: the HTTPS door for AI apps, which apps may use it and what they may do
spec_hash: a02315d5cf441a85
---

# flynnosd.remote

The `[remote]` part of the service settings (`flynnosd.toml`) opens a second door to FlynnOS, over HTTPS with a sign-in, so an AI app such as Claude can reach it from outside your house. The SSH door stays the main one; this is the smaller one. Each app that may use it has its own `[[remote.client]]` entry.

This door is reachable from the internet. Anyone you approve in it can read your records, and with `flynnos:write` can change them. Approving takes your PIN (set with `flynnosd grants set-pin`) or a local approval on the machine. Start with `flynnos:read`, use `profile = "scoped"` for phones, and turn an app off with `enabled = false` when in doubt. With no `[remote]` part there is no remote door.

To change one safely, edit `flynnos.toml` (these keys go under `[service.remote]`), run `flynnos check`, then `flynnos apply --why "reason"`. `flynnos apply` marks every `remote` change NEEDS-YES, so it waits for your yes. Only `[[remote.client]]` changes and `grant_max_days` are picked up by the running service, within about 5 seconds, and a bad edit is logged while the old list stays. Everything else (`enabled`, `listen`, `public_url`, `profile`) needs a restart: add `--restart`. A value that is not allowed stops the service from starting, and the message names the key.

## Example

```toml
[remote]
public_url = "https://mcp.example"
profile = "scoped"
grant_max_days = 90

[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback"]
scopes = ["flynnos:read", "flynnos:write"]
preselect = ["flynnos:read"]
```

## Settings

### remote.enabled
<!-- gem: config-key/flynnosd.remote.enabled | 2216b33bd36f030e -->

Value: bool, default true

Turns the remote door on or off while keeping the rest of `[remote]` in the file. Default true. With `false` no remote listener starts. With no `[remote]` part at all there is no remote door either. A restart is needed.

```toml
[remote]
enabled = false
public_url = "https://mcp.example"
```

### remote.listen
<!-- gem: config-key/flynnosd.remote.listen | d7f9e4a618a5ad8a -->

Value: loopback address, default 127.0.0.1:8790

The address the remote door listens on. Default `127.0.0.1:8790`. It must be a loopback address, because the tunnel or web server that carries the internet traffic connects to it; the service refuses any other address and does not start. Change it only if the port is taken. Note that PERISCOPE's webhook listener and Caddy's `PERISCOPE_HOOK_UPSTREAM` also default to port 8790, so give one of them another port when they share a machine. A restart is needed.

```toml
[remote]
public_url = "https://mcp.example"
listen = "127.0.0.1:8791"
```

### remote.public_url
<!-- gem: config-key/flynnosd.remote.public_url | c35cb8d5a892fade -->

Value: string, required

The address the outside world uses to reach the remote door, for example `https://mcp.example`. Required whenever `[remote]` is present. It must be `https://` and a host with no path, query, login or `@`; a trailing `/` is dropped. It becomes the issuer of the sign-in and the base of the MCP address (`<public_url>/mcp`), so the apps you connect must use exactly this name. A restart is needed.

```toml
[remote]
public_url = "https://mcp.example"
```

### remote.grant_max_days
<!-- gem: config-key/flynnosd.remote.grant_max_days | 59edd2ab561d810c -->

Value: 0..3650, default 365; 0 is no limit

How many days a grant lasts, counted from the day you approve it, however often it is used. After that the app must be approved again. A whole number from 0 to 3650, default 365; 0 means no limit, which you should avoid. Changing it applies to new approvals within a few seconds, with no restart; grants already given keep the end date they were given.

```toml
[remote]
public_url = "https://mcp.example"
grant_max_days = 90
```

### remote.profile
<!-- gem: config-key/flynnosd.remote.profile | b627fbae0349b88a -->

Value: full|scoped, default full; scoped limits the remote door to reads, comment and capture; the rest is on the SSH door

Which tools the remote door offers: `full` or `scoped`. Default `full`: every tool the grant's scopes allow. `scoped` offers only `brief`, `find`, `get`, `history`, `comment`, and `apply` carrying `capture` operations. A call to `plan`, to any other operation, or to `claim`, `release`, `upload` or a device operation answers `not_on_this_door` (nothing is done) and points at the SSH door. `tools/list` leaves those tools out, and a call to one is refused even if sent anyway. A read-only grant stays read-only: the profile only narrows, it never adds. Any other value stops the service from starting.

The profile is read at start. If the file changes while the service runs, it logs `remote.profile changed; restart to apply`. Use `scoped` when a phone should read and drop ideas into the inbox, and everything else stays on the SSH door, where the key is restricted and the actions are audited.

```toml
[remote]
public_url = "https://mcp.example"
profile = "scoped"
```

### remote.client[].client_id
<!-- gem: config-key/flynnosd.remote.client[].client_id | eef3c9be351634a0 -->

Value: string, required: the exact client id URL

The exact address an app presents as its identity, such as `https://app.example/client.json`. It must be an `https://` address with no spaces or `#`, and no two clients may share one. Only clients listed here can sign in: the door does not let apps register themselves. Copy it exactly from the app's own documentation.

```toml
[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback"]
scopes = ["flynnos:read"]
```

### remote.client[].name
<!-- gem: config-key/flynnosd.remote.client[].name | 88cb593535b5f57f -->

Value: string, required

The name shown on the approval page and in `flynnosd grants list`. Required, 1 to 64 characters.

```toml
[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback"]
scopes = ["flynnos:read"]
```

### remote.client[].agent
<!-- gem: config-key/flynnosd.remote.client[].agent | ac99eb193e813b39 -->

Value: string, required: grants write as remote-<agent>

The agent name this app's writes carry in the ledger. A grant writes as `remote-<agent>`, or `remote-<agent>.<label>` when you gave the grant a label. Required: 1 to 24 letters, digits, `_` or `-`, no `.`, and not starting with `remote`, and never `flynn`. Pick a name that tells you which app made a change.

```toml
[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback"]
scopes = ["flynnos:read", "flynnos:write"]
```

### remote.client[].redirect_uris
<!-- gem: config-key/flynnosd.remote.client[].redirect_uris | 9c28a27bc9c568e4 -->

Value: list of strings, required, exact

The addresses the door may send you back to after approval. Required, at least one, each compared exactly. Each must be `https://`, or `http://` on `localhost`, `127.0.0.1` or `[::1]`, with no query or fragment. A loopback entry written without a port matches any port, which suits desktop apps. List only the addresses the app really uses: this is what stops a stranger's page from collecting a sign-in.

```toml
[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback", "http://127.0.0.1/callback"]
scopes = ["flynnos:read"]
```

### remote.client[].scopes
<!-- gem: config-key/flynnosd.remote.client[].scopes | 2a6df12abb785100 -->

Value: list of known scopes, required

The most this app can ever be granted: a list of scopes, required. Known scopes are `flynnos:read`, `flynnos:write` (needs `flynnos:read`), `devices:read`, `devices:write` and `devices:shell` (the last two need `devices:read`). Per-area scopes such as `tickets:read` are refused, since they are not enforced yet. Start with `flynnos:read` alone; the approval page lets you grant less, never more. Lowering this can make an existing grant stop working.

```toml
[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback"]
scopes = ["flynnos:read", "flynnos:write"]
```

### remote.client[].preselect
<!-- gem: config-key/flynnosd.remote.client[].preselect | 08139ce910bfce3f -->

Value: list of scopes, default scopes

Which scopes are ticked on the approval page when the app does not ask for specific ones. A list within `scopes`; default the same as `scopes`. Set it to just `flynnos:read` so approving with one tap gives read-only.

```toml
[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback"]
scopes = ["flynnos:read", "flynnos:write"]
preselect = ["flynnos:read"]
```

### remote.client[].enabled
<!-- gem: config-key/flynnosd.remote.client[].enabled | 42eec473dbe2f0d4 -->

Value: bool, default true

Whether this app may sign in. Default true. With `false` the entry stays in the file but the app is treated as unknown: it cannot start a sign-in, refresh, or call the door, even with a grant it already holds. Use it to cut an app off quickly without deleting its entry.

```toml
[[remote.client]]
client_id = "https://app.example/client.json"
name = "Example app"
agent = "example"
redirect_uris = ["https://app.example/callback"]
scopes = ["flynnos:read"]
enabled = false
```

## See also

- [flynnosd grants](../command/flynnosd_grants.md): approve, list and revoke what apps may do
- [flynnosd.sextant](../settings/flynnosd.sextant.md): the gate that applies to writes from every door
