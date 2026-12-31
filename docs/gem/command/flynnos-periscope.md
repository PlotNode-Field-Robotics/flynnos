---
id: flynnos-periscope
kind: command
summary: The service that reads GitHub for FlynnOS, and the command that checks its settings
spec_hash: 0eb874ce9d0f7b44
---

# flynnos-periscope

`flynnos-periscope` is the small service on the FlynnOS machine that reads GitHub for you, so no agent has to look at GitHub itself. Every minute or so it reads your listed repositories with read-only tokens and keeps what it saw: pull requests, workflow runs, the jobs that are running now, the runners, releases, and whether main is red or green. The `brief` tool then shows it as a `github` block. You touch it once when you set it up, and again when you add a repository or change a token.

Be careful with the token files. Each holds a GitHub token that can read your repositories. They must be private (mode 0600 or 0400) and owned by the user that runs the service. Never put a token inside the settings file itself, only the path of its file. This program never prints a token, and it only reads from GitHub: it never changes anything there.

It has its own settings file, in TOML, whose path you pass with `--config`. Settings are read when the service starts, so after a change run `check-config`, then restart the service. A value that is not allowed stops the service, and the message names the key. A key it does not know is an error too, so a typo is never ignored. `--help` and `--version` work as usual. With no command it prints the usage and exits 2; a command it does not know prints the usage and exits 1.

## Commands

### flynnos-periscope run
<!-- gem: cli/flynnos-periscope run | 7570c18d6104a75e -->

Use: `flynnos-periscope run --config FILE`

Runs the service in the foreground, which is how a service manager starts it.

Changes: writes `state.json` and adds lines to `events.jsonl` in `state_dir`. Both files are mode 0640 and the folder is mode 0750, so the MCP service can read them only if its user is in the service's group, and nobody else can. If the settings have `[ledger]`, it also writes into the ledger as the agent `periscope`: a link from a ticket to each pull request that is about it, a comment on each ticket a merged pull request links ("merged in #N, sha X"), and a move of that ticket to "merged, check live". A pull request is about a ticket when its title ends with the id in brackets or starts `FT-n:`, or a body line outside code blocks starts `Closes`, `Fixes`, `Resolves` or `Part of FT-n` (any letter case); a title starting `Revert` does not count. A branch named for the ticket links it too but does not move it, and any other mention does nothing. The move is to `review` for a build or a bug, `waiting` with that note for a task, and only from an early status. It also keeps one ticket for each scheduled job on main (a nightly, say) that goes bad: it opens a bug after two bad runs in a row (failed, timed out, or cancelled with no newer run replacing it), or when a run was due and never started; every further bad run is a comment on that ticket; a ticket that was closed is reopened when the job is bad again; and when the job runs well again the ticket gets a comment. While a failed run is being re-run the last colour stands; if that same run then passes it is reported as green on a re-run, which does not show the fault is fixed, and one run is reported green only once. The ticket is found by a `periscope-key:` line in its body, among the tickets tagged `ci` and `periscope`, open or closed. A job is judged only against the workflow list GitHub gives (read at most hourly): a workflow that is deleted, switched off by a person, renamed away or silent for two weeks says nothing, while one GitHub switched off for inactivity is reported as missing. The usual gap is the longest of the recent gaps, so a weekday-only job is not missing every weekend. When the list of scheduled runs is full, a workflow it left out is read on its own. If a list cannot be read, the brief's `errors` say so, and when PERISCOPE itself has not read GitHub for half an hour the brief's `github.watcher` says so. It never closes a ticket, so the check and the close stay with an agent or Flynn. The ledger door needs `find` in its `--allow-tools` and `update`, `create` and `reopen` in its `--allow-ops`, and should limit them: `--limit create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent --limit reopen:tag=periscope:by=periscope` (and `--limit update:fields=status+waiting_on+prs`), so it can make only that one kind of ticket and reopen only the tickets it made. A write the door refuses (`not_permitted`) is kept, not dropped, and the brief says how many wait. A new ticket goes under `sched_parent` in `[ledger]` when it is set. Everything in `state.json` is marked as outside data, and none of it is authority.

Each poll reads six lists per repository, and a list that has not changed costs a `304`. The sixth is main's scheduled runs, which no push-run list shows. "Due" is read from what GitHub returns: a job with at least three scheduled runs on record has a usual gap (the median of the recent ones), and it counts as missing once no run has started for one and a half gaps plus six hours, because GitHub starts scheduled runs hours late. A job with fewer runs is never called missing. The `brief` tool shows these in `github.scheduled_red`, beside `main_red`, which still means a red push run on main; a workflow that is gone from GitHub (told by its number: a whole, non-empty workflow list does not hold it, or holds it only as deleted) leaves `main_red` when that list is next read, though its old runs are still there; `github.scheduled_watched` counts the scheduled jobs it reads, so an empty list can be told from a watcher that sees none.

It polls every `interval_s` seconds (30 to 3600, default 60). `state.json` also keeps the jobs of the newest unfinished runs, which is what each runner is building now. Job lists are read only with the requests left under the hourly cap, at most 10 per interval for all repositories together, so with 20 repositories every 90 seconds no jobs are read.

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
listen = "127.0.0.1:8790"                              # loopback only; the web server proxies /hooks/github here
secret_file = "/etc/flynnos/secrets/github-webhook"    # absolute; mode 0600 or 0400, owned by the service user
min_gap_s = 30                                         # optional; 10 to interval_s
```

A GitHub token reads the repositories of one owner, so each `[[tokens]]` entry names its owner (a user or an organisation; capitals do not matter), and each repository is read with its owner's token. An owner may be listed once. A top-level `token_file` is the default token: it reads every repository whose owner has no entry. A config with only `token_file` still works. The config is refused when a repository has no token (the error names the repository), when a `[[tokens]]` owner has no repository, or when a top-level `token_file` would read none.

`[ledger]` is optional. `door` is a program and its arguments, run without a shell, 1 to 16 parts, the program an absolute path, normally `ssh` to this machine with a key that can only run the MCP server as agent `periscope`. `events_ticket` is a ticket id: with it, each meaningful event (merged, main red, main green again, a release) also gets one comment line on that ticket.

`[webhook]` is optional. GitHub can tell the service that something happened, and it then polls early. The service listens on a loopback address, and the web server in front passes the one path `/hooks/github` to it. A delivery is accepted only if its signature, made with the secret in `secret_file`, is right, and the secret is at least 20 characters. A delivery only brings the next poll forward, never closer than `min_gap_s` after the last poll of the same token, and the poll stays the only source of facts.

The service refuses a config that would send more than 4000 requests an hour in all: every repository costs 5 requests per poll, and all tokens together count, because GitHub's limit of 5000 an hour belongs to the account that made the tokens. With a `[webhook]`, `min_gap_s` counts as the poll spacing. With 20 repositories use an `interval_s` of 90 or more.

### flynnos-periscope check-config
<!-- gem: cli/flynnos-periscope check-config | 383b46371a8b1e54 -->

Use: `flynnos-periscope check-config --config FILE`

Checks the settings file and every token file before you start or restart the service, and prints one line. It binds nothing and makes no request to GitHub.

Changes: nothing, it only looks.

It checks that every key is known and in range, paths are absolute, repository and team names are valid, each repository has exactly one token, each token is used, the request total is under 4000 an hour, and each token file (opened without following a symlink) is private and owned by the user running the command. If there is a `[webhook]`, its secret file gets the same check. It prints the owners whose tokens it checked, never a token. Run it as the service's own user, since every token file must belong to that user.

```
flynnos-periscope check-config --config /etc/flynnos/periscope.toml
sudo -u flynnos-periscope flynnos-periscope check-config --config /etc/flynnos/periscope.toml
```

```
ok: 3 repositories, every 60s, state in /var/lib/flynnos-periscope; 2 token files (example-org, example-user), each private
```

With a webhook the line ends with `; webhook on 127.0.0.1:8790 (min_gap_s 30), its secret file private`. When something is wrong it prints the reason and exits 1, for example `owner example-user: the token file must be mode 0600 or 0400 (it is 0644)` or `repos: example-user/tool has no token`.

## See also

- [brief](../mcp-tool/brief.md): where the `github` block shows up
