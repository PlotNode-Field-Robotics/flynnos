# PORTAL live: how it connects to FlynnOS on ARCADE

PORTAL (the Mac window) shows the main view against the real FlynnOS on ARCADE.
This is the connection design (F-029: ARCADE is reached over SSH for now) and
the setup.

## How it connects

```
PORTAL (Mac)                                   ARCADE
 worker thread --- ssh (forced command) --->   flynnos-mcp --agent portal --read-only true
      |   MCP on stdio                              |  (client of the ledger service, flynnosd)
      v   initialize, then tools/call              v
 shared state --> lenses --> panels            the one ledger
```

- **Same path as the Claude app:** PORTAL starts `ssh` and speaks MCP on
  stdio to `flynnos-mcp`. No new port, no new service, nothing on the network
  but SSH (keys only, home network).
- **Its own identity:** the agent name is `portal`. The name is **not** chosen
  by PORTAL: ssh runs the key's forced command, so the name is fixed on ARCADE
  in `authorized_keys`. That is stronger than a self-asserted name, and it keeps
  PORTAL's calls separate from Claude's in history and in LIGHTCYCLE.
- **Read-mostly:** the forced command passes `--read-only true`, so even a
  bug in PORTAL cannot write. PORTAL calls only `get`, `find` and `brief`.
- **Owner actions stay out of MCP (F-015; Touch ID is K-6, #70).** Approving, settings and anything
  only the owner may do will need the owner path (the PIN / owner session on
  ARCADE), not this link. When PORTAL gets such actions (ticket edits by Flynn,
  the question panel) they need: an owner proof step (not an MCP tool), a
  second, separate connection for it, and TRON recording the actor as the owner.
  Until then PORTAL is read-only on purpose.

## Set it up (once)

1. **A key for PORTAL on the Mac** (not the Claude app's key):
   `ssh-keygen -t ed25519 -f ~/.ssh/flynnos-portal -C portal`
2. **On ARCADE**, add one line to the `flynnos` user's `~/.ssh/authorized_keys`
   (one line; adjust the data path to the install):
   ```
   restrict,command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent portal --read-only true" ssh-ed25519 AAAA... portal
   ```
   `restrict` turns off forwarding, ptys and the rest; `command` is the only
   thing the key can run.
3. **On the Mac**, in `~/.config/flynnos/flynnos.toml` (or `$FLYNNOS_CONFIG`):
   ```toml
   [connectors.arcade]
   host = "flynnos@ARCADE-HOST"
   identity = "~/.ssh/flynnos-portal"
   ```
   Unknown keys are errors, so a typo is caught on start.
4. **Run it:** `portal` (or `portal --config path/to/flynnos.toml`).

`ssh flynnos@ARCADE-HOST` with that key must work without a prompt (BatchMode):
accept the host key once by hand first (`ssh -i ~/.ssh/flynnos-portal
flynnos@ARCADE-HOST` just sits waiting for input; press
ctrl-D).

## Trust boundary: flynnos.toml runs code

`flynnos.toml` decides which program PORTAL starts. `ssh_args` go to `ssh`
(`-o ProxyCommand=...` and `-o LocalCommand=...` run commands), and
`transport = "command"` runs any `program`. Treat the file like a shell
profile: only you may write it, and Claude changes it only through the config
tools (F-017), never by editing the file directly. PORTAL itself adds
`ClearAllForwardings=yes` and `--` before the host, caps what the server may
send per line, and strips control and bidi characters from everything the
server says before drawing it.

## What the load screen and panels do when it fails

- No `[connectors.arcade]`: the load screen says so (skipped) and the panels
  say how to configure it.
- Cannot connect (no key, host down, host key changed): the link check fails
  with ssh's own last line, the other checks are skipped, PORTAL opens the main
  view and keeps retrying (2 s, doubling to 30 s).
- Link lost while running: panels keep the last reading, marked
  "link down, showing the last reading", and reconnect on their own.

## Local trial without ARCADE

```toml
[connectors.arcade]
transport = "command"
program = "/path/to/flynnos-mcp"
args = ["--agent", "portal", "--read-only", "true"]
```

This runs a local in-memory `flynnos-mcp` (the Mac's own system numbers).

## Polling and the activity feed

PORTAL polls gently: system every 5 s, tickets every 15 s, logs every 3 s
(the lane list every 10 s), the Claude feed every 2 s. `get @activity` is
filtered on the server: a local caller (the ssh forced command is stdio) sees
every other agent's events but not its own, so PORTAL's polling does not fill
the 150-event window; a remote caller sees only its own agent's events. The
hub in the Claude panel is named after the agent that made the latest turn.

## The pop-up terminal (⌘T)

A real shell on ARCADE inside PORTAL (M-7). It is **not** the `portal` link
above: it logs in as **you**, through your normal ssh setup.

```toml
[portal.terminal]
host = "arcade"        # a Host from ~/.ssh/config (or user@host)
```

- PORTAL runs `ssh -tt -o BatchMode=yes ... -- <host> 'stty cols C rows R;
  exec "$SHELL" -l'` (the host is checked first and follows `--`, so it can
  never be read as an option). The host is passed to `ssh` untouched, so your `~/.ssh/config` (user, key, jump
  host) and your agent decide everything; PORTAL stores no key or password.
- Keys need to work without a prompt (agent or an unencrypted key): PORTAL has
  no tty for ssh to ask on.
- While the session lives it owns the keyboard (esc, `space`, `l` and the rest
  go to the shell). ⌘T hides it and ends the session; ⌘Q still quits PORTAL.
- Without `[portal.terminal]` the pop-up says how to set it up.
- Not done yet: resizing a running session, scrollback, copy and paste,
  Home/End/PageUp/Delete/function keys (the core key set has none), true
  colour (the 16 ANSI colours fold onto the theme's roles), tabs and tiling.

Scope note: this terminal is a full login shell as the owner. Whether it
should instead be limited to the toolkit is Flynn's call; it stays as built
until he decides.

## The tickets view and writing

Once the link is up, the Tickets panel becomes the full tickets view (list,
lanes, edit, move, comment, bulk, capture) on live data. It has an ssh link of
its own, separate from the polling worker, and writes through `plan`/`apply`,
`comment`, the inline `capture` and `mark_seen` applies, and `release`.

- **Who a write is by.** PORTAL is Flynn at the Mac (F-032). The key's forced
  command says `--human flynn`, so every write is stamped `flynn` with the role
  `human` and shown as "Flynn (via Mac app)". The ledger tells it from every
  agent, and it is never the owner: TRON gives the owner role only after an
  owner proof (Touch ID, F-025), which is never carried over MCP (F-015); the
  `human` role is gated exactly like an agent. So create, edit, close,
  comment, capture, lanes and bulk write with no Touch ID, and the view runs
  with `is_owner() = false`: answering a question, closing an unanswered one
  and releasing someone else's claim stay disabled. (Unlocking them takes one
  owner proof, a Touch ID press, per PORTAL session; that is K-6, **#70**, not
  built. Until then Flynn's owner actions are `sudo flynnosd owner ...` on
  ARCADE, `docs/design/owner-local-root.md`.) An older key that
  still says `--agent portal` keeps writing as that agent.
- **Only the forced command sets it.** An agent's ssh key has its own forced
  command with `--agent NAME` and cannot add flags. The name `flynn` is
  reserved: `--agent flynn`, an HTTP `x-flynnos-agent: flynn` header, a hub
  hello naming `flynn` without `human`, and a remote client called `flynn` are
  all refused, and `--human` cannot be combined with `--agent`, `--http` or
  `--hub`. One limit: the shared ledger service trusts its socket (same user,
  mode 0600) for who a client is, as it does for agent names; code already
  running as that user could claim `human`, but never owner. The same holds
  for a local agent that starts `flynnos-mcp` from its own MCP config: it can
  pass `--human flynn` (same user, never owner), and could then undo Flynn's
  human writes (`undo.rs`). That is the known limit; the protection is for
  forced-command ssh keys.
- **Read-only key.** If the key's forced command says `--read-only true`, the
  server refuses every write as `read_only`. The view then shows a
  `READ-ONLY` banner in its status line instead of failing silently, and stops
  sending `mark_seen`.
- **To let PORTAL write**, change only the forced command of PORTAL's key on
  ARCADE (the key and `restrict` stay; `--agent portal` becomes `--human flynn`):

  ```
  restrict,command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --human flynn --session mac-app --read-only false" ssh-ed25519 AAAA... portal
  ```

  The same key is used for the polling worker, which only reads.
- Limits for now: each action blocks the window for one round trip; the
  server's `find` filters by equality and orders by `id`, `updated` or
  `urgency` only, `group_by` is not sent, and `get` carries the last comment
  only, so the detail shows the newest comment.

## The UI tour (CI)

`.github/workflows/portal-ui-tour.yml` builds PORTAL and a real `flynnos-mcp`
on the free macOS runner, seeds a temporary ledger
(`cargo run -p portal-live --example tour_seed`), points PORTAL at it with a
`transport = "command"` connector and plays `crates/portal/tour/ui-tour.txt`
(`portal --tour steps.txt --out DIR`): one frame per step, uploaded as the
`portal-ui-tour` artifact. It runs on pull requests that touch PORTAL or the
UI core, and by hand. Edit the tour file to add steps; a step whose keys do
nothing still gives a frame.
