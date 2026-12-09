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
state_dir = "/var/lib/flynnos/periscope"               # absolute
token_file = "/etc/flynnos/secrets/github-readonly"    # absolute; mode 0600 or 0400, owned by the service user
[repos]
"example-org/app" = "core"                             # owner/name = team; 1 to 20 repositories
```

Each poll rewrites `state_dir/state.json` (readable by the MCP hub, mode 0644) and adds one JSON line per new event to `state_dir/events.jsonl`. It logs one line per poll and one per event, never the token. After HTTP 403, 429 or a network error it waits twice as long each time, up to 15 minutes; after a 401 it reads the token file again. Stop it with SIGTERM: files are written whole, so a stop loses nothing. Built only with the `service` feature. Point `[sextant] periscope_state` in flynnosd's config at the state file to show it in `brief`.
