---
id: flynnos-periscope run
kind: cli
summary: flynnos-periscope run --config FILE
spec_hash: be5275bf97a5a44a
---

# flynnos-periscope run

Runs PERISCOPE on ARCADE: it reads GitHub once a minute (or every `interval_s` seconds) with a read-only token, so no agent ever has to check GitHub itself. `brief` then shows a `github` block: what merged, main going red or green, releases, the run queue and the open pull requests.

```
flynnos-periscope run --config /etc/flynnos/periscope.toml
```

```toml
interval_s = 60                                        # 30 to 3600
state_dir = "/var/lib/flynnos-periscope"               # absolute
token_file = "/etc/flynnos/secrets/github-readonly"    # absolute; mode 0600 or 0400, owned by the service user
[repos]
"example-org/app" = "core"                             # owner/name = team; 1 to 20 repositories
```

Each poll rewrites `state_dir/state.json` and adds one JSON line per new event to `state_dir/events.jsonl`. Both files are mode 0640 and `state_dir` is mode 0750, so the MCP hub's user can read them only if it is in the periscope user's group (add it, for example with `usermod -aG`); nobody else can. The service refuses a config that would send more than 4000 requests an hour (repositories x 5 lists x polls an hour): with 20 repositories use `interval_s` of 90 or more.

Each line of `events.jsonl` carries the event's dedupe `key`. Delivery is at least once: if the service stops between appending a line and saving `state.json`, the same event can be appended again after the restart, so a reader that acts on events should skip a `key` it has already seen.

It logs one line per poll and one per event, never the token. After a network error, HTTP 401, 403, 429 or a 5xx it waits twice as long each time, up to 15 minutes (at least the `Retry-After` seconds GitHub sends with a 403 or 429, up to an hour); after a 401 it reads the token file again. A problem with one repository (a 404, a redirect, a reply it cannot read) is logged once when it changes and does not slow the others. The token file is opened without following a symlink. Environment proxy settings are ignored. Stop it with SIGTERM: files are written whole, so a stop loses nothing. Built only with the `service` feature. Point `[sextant] periscope_state` in flynnosd's config at the state file to show it in `brief`.

On ARCADE it runs as its own user `flynnos-periscope` (unit `scripts/flynnos-periscope.service`), which alone owns the token file. That user must be able to read `/etc/flynnos/periscope.toml` and reach the token file's folder; if it cannot, the service stops at start (exit 1) and is not retried, and the journal says why. Every user that serves `brief` (normally `flynnos`) must be in the `flynnos-periscope` group, or the `github` block quietly stays out. `scripts/arcade-update.sh` installs and restarts it.
