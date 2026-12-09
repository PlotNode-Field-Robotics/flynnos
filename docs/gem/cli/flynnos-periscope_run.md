---
id: flynnos-periscope run
kind: cli
summary: flynnos-periscope run --config FILE
spec_hash: 2de7893553dc89a0
---

# flynnos-periscope run

Runs PERISCOPE on ARCADE: it reads GitHub once a minute (or every `interval_s` seconds) with read-only tokens, so no agent ever has to check GitHub itself. `brief` then shows a `github` block: what merged, main going red or green, releases, the run queue and the open pull requests.

```
flynnos-periscope run --config /etc/flynnos/periscope.toml
```

```toml
interval_s = 60                                        # 30 to 3600
state_dir = "/var/lib/flynnos-periscope"               # absolute

[[tokens]]                                             # one read-only token per GitHub owner
owner = "example-org"
token_file = "/etc/flynnos/secrets/github-example-org"   # absolute; mode 0600 or 0400, owned by the service user

[[tokens]]
owner = "example-user"
token_file = "/etc/flynnos/secrets/github-example-user"

[repos]
"example-org/app" = "core"                             # owner/name = team; 1 to 20 repositories
"example-org/site" = "core"
"example-user/tool" = "lab"
```

A fine-grained GitHub token reads one owner's repositories only, so each `[[tokens]]` entry names its owner (a user or an organisation; upper and lower case are the same) and each repository is read with its owner's token. An owner may be listed once. A top-level `token_file = "..."` is the default token: it reads every repository whose owner has no `[[tokens]]` entry, so an older config with just `token_file` and no `[[tokens]]` still works unchanged. The config is refused when a repository has no token (the error names the repository), when a `[[tokens]]` owner has no repository, or when a top-level `token_file` would read no repository.

Each poll rewrites `state_dir/state.json` and adds one JSON line per new event to `state_dir/events.jsonl`. Both files are mode 0640 and `state_dir` is mode 0750, so the MCP hub's user can read them only if it is in the periscope user's group (add it, for example with `usermod -aG`); nobody else can. The service refuses a config that would send more than 4000 requests an hour in all (every repository x 5 lists x polls an hour, all tokens together, because GitHub's limit of 5000 an hour belongs to the account that made the tokens and they share it): with 20 repositories use `interval_s` of 90 or more, however many tokens they are split over.

Each line of `events.jsonl` carries the event's dedupe `key`. Delivery is at least once: if the service stops between appending a line and saving `state.json`, the same event can be appended again after the restart, so a reader that acts on events should skip a `key` it has already seen.

It logs one line per poll and one per event, never a token. After a network error, HTTP 401, 403, 429 or a 5xx on one token's repositories it waits twice as long each time before reading that token's repositories again, up to 15 minutes (at least the `Retry-After` seconds GitHub sends with a 403 or 429, up to an hour); the other tokens' repositories keep the normal interval. A rate-limit reply (a 429, or a 403 with `Retry-After` or with no requests left) backs off every token, since they share one limit. After a 401 it reads that token's file again (only that one), so replacing a token file needs no restart. A problem with one repository (a 404, a redirect, a reply it cannot read) is logged once when it changes and does not slow the others. The token file is opened without following a symlink. Environment proxy settings are ignored. Stop it with SIGTERM: files are written whole, so a stop loses nothing. Built only with the `service` feature. Point `[sextant] periscope_state` in flynnosd's config at the state file to show it in `brief`.

On ARCADE it runs as its own user `flynnos-periscope` (unit `scripts/flynnos-periscope.service`), which alone owns the token files. That user must be able to read `/etc/flynnos/periscope.toml` and reach the token files' folder; if it cannot, the service stops at start (exit 1) and is not retried, and the journal says why. Every user that serves `brief` (normally `flynnos`) must be in the `flynnos-periscope` group, or the `github` block quietly stays out. `scripts/arcade-update.sh` installs and restarts it.
