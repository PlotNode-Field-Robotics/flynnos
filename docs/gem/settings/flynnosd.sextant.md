---
id: flynnosd.sextant
kind: settings
summary: The [sextant] part of the service settings: sessions, the freshness gate, the anchor card and the SSH key check
spec_hash: 50d8398c27c076a9
---

# flynnosd.sextant

The `[sextant]` part of the service settings (`flynnosd.toml`) controls orientation: how FlynnOS keeps track of which session has read what, whether a session that is behind may write, what the anchor card says, and which SSH key counts as which surface. You would touch it to make the gate stricter, to name a new surface, or to give a worker key an end date.

Two keys can lock out a working surface: `gate = "enforce"` refuses writes from a session that is behind, and `ssh_identity = "enforce"` refuses an SSH key that is not listed. Both ship in `warn` and stay there until you choose. Every key is optional, and with no `[sextant]` part the defaults below apply.

To change one safely, edit `flynnos.toml` (these keys go under `[service.sextant]`), run `flynnos check`, then `flynnos apply --why "reason" --restart`. The service reads `[sextant]` once when it starts, and a running hub reads it once at its own start, so a change needs the restart. A value that is not allowed stops the service from starting, and the message names the key.

## Example

```toml
[sextant]
gate = "warn"
stale_after_min = 240
goal = "Keep the shed solar running"
principals = ["desk-a", "code", "runner"]
exempt_agents = ["runner"]
```

## Settings

### sextant.gate
<!-- gem: config-key/flynnosd.sextant.gate | 370587e1aa868179 -->

Value: off|warn|enforce, default warn; restart to change

Whether a session must have read `brief` recently before it may change anything: `off`, `warn` or `enforce`. Default `warn`. The gate covers `plan`, `apply`, `comment` and `claim`. People, read-only connections and the agents in `exempt_agents` are never gated.

A session is behind when it never called `brief`, when its last `brief` is older than `stale_after_min`, when more than `stale_after_events` events by others happened since, or when an unacknowledged safety retraction touches the item. In `warn` the write goes through and the footer of the answer says `gate:warn(...)` with the reasons. In `enforce` the write is refused with `orient_required`, and the answer carries the briefing, so the retry that follows is already oriented. `off` says nothing. Turning on `enforce` is your decision: do it after you have seen `warn` stay quiet for your usual sessions.

```toml
[sextant]
gate = "warn"
```

### sextant.stale_after_min
<!-- gem: config-key/flynnosd.sextant.stale_after_min | b192d2b50893a8d8 -->

Value: 1..10080 minutes, default 240: a session whose last brief is older is stale

How many minutes after its last `brief` a session counts as behind (reason `stale_time` in the gate). Default 240, from 1 to 10080. A session that never called `brief` is behind at once. Lower it if you want agents to re-read often.

```toml
[sextant]
stale_after_min = 120
```

### sextant.stale_after_events
<!-- gem: config-key/flynnosd.sextant.stale_after_events | 246f20a7ad215984 -->

Value: 1..1000000, default 200: events by others since a session's cursor that make it stale

How many events by other writers since a session's last read make it behind (reason `stale_drift`). Default 200, from 1 to 1000000. Lower it on a busy ledger so a session re-reads sooner.

```toml
[sextant]
stale_after_events = 100
```

### sextant.drift_quiet
<!-- gem: config-key/flynnosd.sextant.drift_quiet | 8b736afa8e7eb743 -->

Value: 1..1000000, default 20: the drift count the footer stays quiet below

How many changes by others a session may have missed before the footer starts to say so. Below this number the footer stays quiet; at or above it the footer names what you read that changed (`changed:FT-4`) or shows `drift:N`, and `brief` includes a `drift` block with who changed things. Default 20, from 1 to 1000000. It only changes what is shown, never what is allowed.

```toml
[sextant]
drift_quiet = 20
```

### sextant.peers_window_min
<!-- gem: config-key/flynnosd.sextant.peers_window_min | 602fea249825042d -->

Value: 1..30 minutes, default 30: another session not heard from within this is left out of the brief's others line

How many minutes of silence make another session drop out of the `others` list in `brief`. Default 30, from 1 to 30: a session is never counted awake past 30 minutes, so this key can only shorten it. The list shows the most recently heard first and at most 8 rows. Lower it if the list shows sessions that are long gone.

```toml
[sextant]
peers_window_min = 10
```

### sextant.retention_days
<!-- gem: config-key/flynnosd.sextant.retention_days | cc06aa5e322feb1a -->

Value: 1..3650, default 90: day files of the operational store older than this leave the live set (replayed at start)

How many days a day file of the orientation store (under `sextant/` in the data folder) stays in the live set: the files the service replays when it starts, whose sessions it holds in memory. When the service starts and at each new day, older files leave that set. What happens to them is [sextant.archive](#sextantarchive). Default 90, from 1 to 3650. A larger number means more memory and a slower start; you do not need one to keep the read log. This is only about the orientation notes, not the ledger. A session still in use is carried forward into today's file, so it is not lost.

```toml
[sextant]
retention_days = 90
```

### sextant.archive
<!-- gem: config-key/flynnosd.sextant.archive | 86b4f8705bd3beb9 -->

Value: bool, default true: keep the day files that leave the live set in sextant/archive/; false deletes them

Whether the read log is kept for good. With `true` (the default) a day file that leaves the live set is moved, unchanged, to `sextant/archive/` in the data folder. The service never replays it and never deletes it, so it costs disk space only; remove files by hand if you ever want to. A name already there is never written over: the newer file gets a number (`2026-01-01.1.jsonl`). The `sextant open` log line gives `archived_files` and `archived_bytes`. With `false` the file is deleted, as before; files already in the archive stay. This setting and `retention_days` are read by flynnosd only: a hub or stdio server that serves a data folder without flynnosd always keeps 90 days live and archives the older files.

```toml
[sextant]
archive = true
```

### sextant.journal
<!-- gem: config-key/flynnosd.sextant.journal | eff85e15d477afcc -->

Value: bool, default true: note refused calls and advice, shape only, in journal/ (kept like the day files above) and put one hash a day of it and of the read log in the ledger

Whether FlynnOS keeps a journal of what went wrong. With `true` (the default) each refused call, each plan that was never applied and each piece of advice shown is one line in a day file under `journal/` in the data folder. A line holds the shape only: the time, the session, its work order, the tool, how long the call took, a result code and item ids. It never holds what was sent or any text. The files follow [sextant.retention_days](#sextantretention_days) and [sextant.archive](#sextantarchive). A day's file stops growing at 16 MiB. If the disk is full or the file cannot be written, lines are lost and the call goes on; the service log says how many.

Once a day is over, the ledger records one hash and line count of its journal file and one of its read log, once each, so a later change to either file shows. A day missed while the service was off is made up for up to seven days back. With `false` nothing new is written or hashed, and files already there stay. Restart to change.

Plans waiting to be applied are watched in memory, so a restart forgets them and they are not noted.

```toml
[sextant]
journal = true
```

### sextant.budget_default
<!-- gem: config-key/flynnosd.sextant.budget_default | af4476959708de59 -->

Value: 400..100000 tokens, default 8000: the brief budget when none is given

The size, in tokens, that `brief` aims for when the caller does not ask for one. Default 8000, from 400 to 100000. `brief` never goes below 500 whatever you set, and a caller's own `budget` wins. Lower it to keep sessions small; raise it for more detail at the start.

```toml
[sextant]
budget_default = 6000
```

### sextant.goal
<!-- gem: config-key/flynnosd.sextant.goal | 9ecc123ebf9a21d1 -->

Value: one line of text up to 200 characters, default empty: owner text on the card

One line of your own words shown on the anchor card, the signed card each session reads first. Up to 200 characters, no control characters, default empty. It is the only free text on the card, and it comes from this file alone, so nothing an agent writes can end up there.

```toml
[sextant]
goal = "Keep the shed solar running"
```

### sextant.principals
<!-- gem: config-key/flynnosd.sextant.principals | 349ea845e1301eb5 -->

Value: list of agent names, default desk-a desk-b code hook phone runner: the known surfaces

The names of the surfaces you expect, one per SSH key in front of the service. A caller whose name is not listed is still served, but `brief` reports `unknown_principal` in its health. Remote connector grants (`remote-...`) are always known, and an empty list counts everyone as known. A name is letters, digits, `.`, `_` and `-`, up to 48 characters, no repeats, at most 32, and never `remote-...` or `flynn`. Default `desk-a`, `desk-b`, `code`, `hook`, `phone`, `runner`. Setting it replaces the list.

```toml
[sextant]
principals = ["desk-a", "desk-b", "code", "hook", "phone", "runner"]
```

### sextant.exempt_agents
<!-- gem: config-key/flynnosd.sextant.exempt_agents | 7a512b1aecafc3e2 -->

Value: list of agent names, default none: agents the gate never refuses

Agents the freshness gate never refuses or warns, such as an unattended runner that cannot call `brief`. Same name rules as `principals`. Default none. Each name you add is a surface that can write without having read, so keep the list short.

```toml
[sextant]
exempt_agents = ["runner"]
```

### sextant.card_key
<!-- gem: config-key/flynnosd.sextant.card_key | 760bc63b8ce77210 -->

Value: secret name, default sextant-card-key: the card signing key in the secrets store (never the key)

The name of the secret that holds the key that signs the anchor card. It is a name, never the key. Default `sextant-card-key`. Letters, digits, `.`, `_` and `-` only; anything else is refused. Make the key once with `flynnosd sextant keygen`. Without a key the card is served unsigned. `flynnos.toml` accepts this key without treating it as a secret.

```toml
[sextant]
card_key = "sextant-card-key"
```

### sextant.ssh_identity
<!-- gem: config-key/flynnosd.sextant.ssh_identity | da216c98e78d88af -->

Value: off|warn|enforce, default warn: what the SSH key check does (warn serves a listed key's agent and flags the rest; enforce refuses an unlisted or mismatched key)

What the service does with the SSH key a client signed in with: `off`, `warn` or `enforce`. Default `warn`.

`enforce` can lock a surface out. It refuses a key that is not listed in `ssh_keys`, a client that sent no key, and a key that disagrees with the `--agent` name in its forced command. Turn it on only after every surface shows `match` under `actor.key` in `brief`, and keep another way in. While it is on, a marker file next to the settings keeps every running hub in `enforce` even if the settings file goes missing.

In `warn` a listed key is served as its own agent, and anything else is still let in but flagged in `actor.key` (`unlisted`, `mismatch` or `missing`). With `off` the key is not looked at. The SSH server needs `ExposeAuthInfo yes` for the service user, or no key arrives. SSH certificates are not supported: list plain keys.

```toml
[sextant]
ssh_identity = "warn"
```

### sextant.ssh_keys
<!-- gem: config-key/flynnosd.sextant.ssh_keys | d02632354f40bc97 -->

Value: table of agent = "SHA256:..." (ssh-keygen -lf key.pub), default empty: which SSH key is which surface, one key each; flynn = the --human door

Which SSH key is which surface: one line per agent, the key's fingerprint as `ssh-keygen -lf key.pub` prints it (`SHA256:` and 43 characters). Fingerprints are public; never write a key here. One key per surface, and the same fingerprint twice is refused. Up to 32 lines. With a key listed, the key you signed in with decides who you are, not the `--agent` name in the forced command. The name `flynn` is the `--human` door: that key works only with `--human`, and no key turns an agent into Flynn. Default empty.

`flynnos bridge keyline` prints a whole `authorized_keys` line for a surface, with its end date and where it may be used from.

```toml
[sextant.ssh_keys]
desk-a = "SHA256:abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG"
code = "SHA256:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefg0123456789"
```

### sextant.ssh_expires
<!-- gem: config-key/flynnosd.sextant.ssh_expires | 1154cdc0ad4c3664 -->

Value: table of agent = "YYYY-MM-DD", default empty: the day a worker key stops being accepted (the expiry-time option of its authorized_keys line); the agent must be in ssh_keys

Gives a worker key an end date: one line per agent, `agent = "YYYY-MM-DD"`. The agent must already be in `ssh_keys`. The date goes into that key's `authorized_keys` line as `expiry-time="YYYYMMDD"`, which the SSH server enforces itself: from the start of that day, in the system time zone, the key is refused. `flynnos bridge doctor` warns when a line lacks the date, differs from it, or is past it or within 14 days of it. To renew, change the date here with `flynnos apply` and replace the line's `expiry-time` by hand; the settings alone do not change the line. Default empty.

```toml
[sextant.ssh_keys]
runner = "SHA256:abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG"

[sextant.ssh_expires]
runner = "2027-01-31"
```

### sextant.periscope_state
<!-- gem: config-key/flynnosd.sextant.periscope_state | e5f1eef5c6be2392 -->

Value: absolute path, default none: PERISCOPE's state.json; when set, brief shows a github block from it

The absolute path of PERISCOPE's `state.json`. Set it and `brief` shows a `github` block: what happened on GitHub since that session's last `brief`, main's failing workflows, the run queue and the open pull requests. An open pull request shows its title only when its branch is in the repository itself or its author is the owner; anyone else's is listed by number, as from an outside author. Without it (the default) there is no block, and a missing or broken file just leaves the block out.

The file is written by `flynnos-periscope run` with mode 0640 in a 0750 folder, so the user that runs the MCP hub must be in the PERISCOPE user's group to read it. The service opens it without following a symlink and reads at most 16 MiB. Agents read GitHub through `brief` and never call GitHub themselves.

```toml
[sextant]
periscope_state = "/var/lib/flynnos-periscope/state.json"
```

### sextant.portal_origin
<!-- gem: config-key/flynnosd.sextant.portal_origin | ae8066d28c355475 -->

Value: origin like https://portal.example, default none: the Portal the MCP Apps cockpit links to (https, or http on loopback; no path); unset means no links

The address of your Portal that the cockpit card in Claude's apps links to, such as `https://portal.example`. It must be `https://host[:port]`, or `http://` on a loopback address, with a real host and no path, query or login; a trailing `/` is removed. Default none, and then the cockpit shows no Portal links. The service writes it into the settings file the shared MCP hub reads, so every client sees the same links; a hub takes a new value when it next starts. The hub no longer reads the old `FLYNNOS_PORTAL_ORIGIN` environment variable.

```toml
[sextant]
portal_origin = "https://portal.example"
```

### sextant.open_pr_cap
<!-- gem: config-key/flynnosd.sextant.open_pr_cap | 84a901a90b2fcc13 -->

Value: 0..1000, default 0 (off): when more than this many pull requests are open, brief-checked claims on build tickets are refused until some merge

Stops unmerged work piling up (Bosun). When it is above 0 and PERISCOPE sees more than this many open pull requests across the repositories it watches (drafts and bot PRs count), a `claim` that includes a ticket of kind `build` is refused with `not_permitted`, naming the count and the cap. Claims on other kinds, renewals and releases are never affected. Default 0, which is off, so nothing is blocked. It needs `periscope_state`; without it the cap does nothing. The service writes it into the settings file the shared MCP hub reads, so a hub takes a new value when it next starts.

```toml
[sextant]
open_pr_cap = 12
```

## See also

- [flynnosd.records](../settings/flynnosd.records.md): the checkpoints and rules the sessions work with
- [flynnos bridge](../command/flynnos_bridge.md): `keyline` and `doctor` write and check the SSH key lines
- [flynnosd](../command/flynnosd.md): `flynnosd sextant keygen` makes the card key
