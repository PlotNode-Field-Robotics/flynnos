---
id: flynnosd.remote.profile
kind: config-key
summary: flynnosd config key `remote.profile`
spec_hash: b627fbae0349b88a
---

# flynnosd.remote.profile

`[remote] profile` picks which tools the remote connector door (HTTPS with OAuth) offers. SSH stays the main door; the connector is the smaller one.

- `full` (the default, and how the door behaved before this key existed): every tool the grant's scopes allow.
- `scoped`: only `brief`, `find`, `get`, `history`, `comment`, and `apply` carrying `capture` ops and nothing else. `plan`, any other op, `claim`, `release`, `upload` and device ops answer `not_on_this_door` (nothing is done) with a `legal_next` entry `{"door": "ssh"}` pointing at the SSH door. `tools/list` leaves the other tools out, and a call to one is refused even if it is sent anyway. Shell, equipment and secrets are never offered on this door in either profile. Read-only grants (bots, Grok) stay read-only: the profile only narrows, it never adds.

```toml
[remote]
public_url = "https://mcp.example"
profile = "scoped"
```

The profile is read when the service starts, so a change needs a restart. Change it with `flynnos apply` as `[service.remote] profile = "scoped"` (any `[service.remote]` change is marked `NEEDS-YES` in the preview, so it waits for Flynn's yes; the preview does not say RESTART, but the restart is still needed: flynnosd logs "remote.profile changed; restart to apply" if the file changes while it runs); `flynnos rollback` puts it back. Any other value is an error that names the key.

Why: a remote session should be able to read and drop ideas into the inbox from a phone, while planning, claiming, uploading and every other write stay on the SSH door where the key is restricted and the actions are audited.
