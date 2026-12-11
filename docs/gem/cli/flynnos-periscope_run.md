---
id: flynnos-periscope run
kind: cli
summary: flynnos-periscope run --config FILE
spec_hash: 2454e504979acea5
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

[ledger]                                               # optional: write links and comments
door = ["/usr/bin/ssh", "-F", "/var/lib/flynnos-periscope/door/config", "flynnos-periscope-door"]
events_ticket = "FT-1"                                 # optional: one comment per meaningful event

[webhook]                                              # optional: GitHub webhooks hurry the poll
listen = "127.0.0.1:8790"                              # loopback only; Caddy proxies /hooks/github here
secret_file = "/etc/flynnos/secrets/github-webhook"    # absolute; mode 0600 or 0400, owned by the service user
min_gap_s = 30                                         # optional; 10 to interval_s
```

A fine-grained GitHub token reads one owner's repositories only, so each `[[tokens]]` entry names its owner (a user or an organisation; upper and lower case are the same) and each repository is read with its owner's token. An owner may be listed once. A top-level `token_file = "..."` is the default token: it reads every repository whose owner has no `[[tokens]]` entry, so an older config with just `token_file` and no `[[tokens]]` still works unchanged. The config is refused when a repository has no token (the error names the repository), when a `[[tokens]]` owner has no repository, or when a top-level `token_file` would read no repository.

Each poll rewrites `state_dir/state.json` and adds one JSON line per new event to `state_dir/events.jsonl`. Both files are mode 0640 and `state_dir` is mode 0750, so the MCP hub's user can read them only if it is in the periscope user's group (add it, for example with `usermod -aG`); nobody else can. The service refuses a config that would send more than 4000 requests an hour in all (every repository x 5 lists x polls an hour, all tokens together, because GitHub's limit of 5000 an hour belongs to the account that made the tokens and they share it): with 20 repositories use `interval_s` of 90 or more, however many tokens they are split over.

Besides pull requests and runs, `state.json` keeps the jobs of the newest unfinished runs (job, workflow, branch, status, runner, runner labels, start): what each runner is building now. Job lists are read only with the requests the cap leaves over (at most 10 an interval for all repositories together, each poll taking its repositories' share, so tokens on their own schedules never add up past it), so they never push a config over 4000 an hour; with 20 repositories every 90 seconds there is no room and no jobs are read. Job lists are not cached. The file says it is outside data (`provenance`), and none of it is authority or goes into the ledger.

With `[ledger]`, PERISCOPE also writes into the ledger, as its own agent `periscope`, through the normal tools:

- **Auto-link**: a pull request whose title, branch or body names `FT-12` gets the link `FT-12 references gh:owner/repo#N`. It reads the ticket first and links only when that link is not there yet. An open pull request links only when its branch is in the repository itself or its author is the owner or a collaborator of it (an organisation member is not enough: members need not have write access); a pull request from someone else's fork links nothing until it is merged (anyone can open one naming any ticket).
- **Merge comment**: when a pull request that names `FT-12` merges, it comments "PR owner/repo#N merged" with the title (outside text) on FT-12.
- **Event lines**: with `events_ticket`, each meaningful event (a merge, main going red, main green again, a release) is also one comment on that ticket.

It never closes, edits or moves a ticket: it only sends `brief` (once, for a session it keeps), `get`, `comment`, and a plan whose only op is `link`. Each write has a stable key (and an idempotency key made from it), so nothing is written twice; the writes still to send wait in `state_dir/outbox.json` (at most 200, 20 sent a turn) and are retried while the ledger cannot be reached. When the queue is full a new link waits for a later poll (links are found again every poll), and a merge comment pushes out the oldest link, never another comment. A link to a ticket someone has claimed waits, without counting as a failure, for up to 7 days: it goes to the back of the queue and sits out 10 minutes each time (kept in the saved outbox, so a restart does not cut it short), so it never holds up the writes behind it. A write for a ticket that does not exist or is closed is dropped at once, and one the ledger refuses five times for another reason is dropped too; each drop is logged.

**Keep `[ledger]` off until ARCADE runs a `flynnos-mcp` that knows `--allow-tools` (FT-452, PR #363).** The forced command below carries the door allowlist `--allow-tools brief,get,comment,plan,apply --allow-ops link`, so the key can only orient, read, comment and link: no other tool, no other op, and no plan but its own. An older `flynnos-mcp` stops at the unknown flag, so the door stays shut rather than opening wide.

The door is a program run with its arguments (no shell), normally `ssh` to this machine's own sshd, so no new listener opens. On ARCADE: make the door folder first (`sudo install -d -m 0700 -o flynnos-periscope -g flynnos-periscope /var/lib/flynnos-periscope/door`), then a key for the service (`sudo -u flynnos-periscope ssh-keygen -q -t ed25519 -N '' -C 'flynnos-periscope door' -f /var/lib/flynnos-periscope/door/key`), add its public half to the `flynnos` account's `authorized_keys` locked to one command, `restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent periscope --read-only false --allow-tools brief,get,comment,plan,apply --allow-ops link" <key.pub>`, and write `/var/lib/flynnos-periscope/door/config` with a `Host flynnos-periscope-door` block (`HostName 127.0.0.1`, `User flynnos`, `IdentityFile` the key, `IdentitiesOnly yes`, `UserKnownHostsFile` a file in the same folder holding this machine's host key, `StrictHostKeyChecking yes`, `BatchMode yes`). `periscope` must not be listed as an import agent. To take the access away, remove that `authorized_keys` line.

With `[webhook]` (FT-181), GitHub also tells PERISCOPE the moment something happens. GitHub posts each delivery to `/hooks/github` on the Portal host; Caddy proxies that one path to `listen` on loopback. A delivery is taken only when its `X-Hub-Signature-256` is the HMAC-SHA256 of the body under the secret in `secret_file` (checked in constant time), its event is one PERISCOPE uses (`pull_request`, `workflow_run`, `workflow_job`, `check_suite`, `push`, `release`; `ping` is answered too) and its body is at most 1 MiB of JSON naming the repository. Everything else (another method or path, no or a bad signature, another secret, a larger body, another event, a malformed request) gets the same bare `404`. A taken delivery is answered `204`, and its delivery id is remembered (the newest 4096), so a replay is answered `204` again and does nothing. A delivery is never a fact: it only brings the next poll of that repository's token forward, no closer than `min_gap_s` after its last poll and not while that token backs off, and the poll reads GitHub as usual. So a forged, replayed or lost delivery cannot add anything the poll would not, and the poll every `interval_s` stays the safety net. The rate cap counts with `min_gap_s`. One log line per delivery (the event, the repository, or why it was refused), never the secret, a signature or a body. A secret file that is not private, a non-loopback `listen` or a port already taken stops the service at start.

Each line of `events.jsonl` carries the event's dedupe `key`. Delivery is at least once: if the service stops between appending a line and saving `state.json`, the same event can be appended again after the restart, so a reader that acts on events should skip a `key` it has already seen.

It logs one line per poll and one per event, never a token. After a network error, HTTP 401, 403, 429 or a 5xx on one token's repositories it waits twice as long each time before reading that token's repositories again, up to 15 minutes (at least the `Retry-After` seconds GitHub sends with a 403 or 429, up to an hour); the other tokens' repositories keep the normal interval. A rate-limit reply (a 429, or a 403 with `Retry-After` or with no requests left) backs off every token, since they share one limit. After a 401 it reads that token's file again (only that one), so replacing a token file needs no restart. A problem with one repository (a 404, a redirect, a reply it cannot read) is logged once when it changes and does not slow the others. The token file is opened without following a symlink. Environment proxy settings are ignored. Stop it with SIGTERM: files are written whole, so a stop loses nothing. Built only with the `service` feature. Point `[sextant] periscope_state` in flynnosd's config at the state file to show it in `brief`.

On ARCADE it runs as its own user `flynnos-periscope` (unit `scripts/flynnos-periscope.service`), which alone owns the token files. That user must be able to read `/etc/flynnos/periscope.toml` and reach the token files' folder; if it cannot, the service stops at start (exit 1) and is not retried, and the journal says why. Every user that serves `brief` (normally `flynnos`) must be in the `flynnos-periscope` group, or the `github` block quietly stays out. `scripts/arcade-update.sh` installs and restarts it.
