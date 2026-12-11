---
id: flynnos.copy
kind: config-key
summary: flynnos config key `copy`
spec_hash: ce11c29f905feb8d
---

# flynnos.copy

The nightly copy's settings, one table: `[copy]`, with `[machine.NAME.copy]` laid over it for one machine. `flynnos-copy` reads it; `flynnos apply` checks it but writes no file from it. Every key is optional.

- `mode`: `verify` (default) only compares the repo with FlynnOS and writes nothing; `write` commits what changed and pushes it.
- `repo_dir`, `state_dir`: the copy's own working clone, and the folder with its lock, state and `last.json`.
- `remote`, `branch`: where it pushes (never with force). Write mode accepts only `git@github.com:<owner>/everything-app.git`; git itself is always `/usr/bin/git`, not a setting.
- `public_repo`: the public repo the F series is read from (read only).
- `door_read`, `door_write`: the names of the read-only door alias and of the alias used only for the failure comment.
- `on_hand_edit`: `skip_path` (default) leaves a path someone edited by hand alone and writes the rest; `stop` writes nothing.
- `push_retries`: how many times to start over when the push is refused because the repo moved (default 3).
- `switch_marker`: set once at the switch, `m:<number>`.
- `deploy_key_path`, `known_hosts_path`: the paths of the deploy key and the pinned known_hosts. Only paths: the key itself is never written here.
- `sea_ticket`: the standing ticket that gets a comment when a run fails.
- `plugin_connector_url`: the `https` URL of the remote MCP endpoint that the plugin `flynnos-copy plugin-render` writes into its connector entry (`.mcp.json`). Empty by default and never in code: with it unset, `plugin-render` refuses. A plain host, optional port and path; no user info, query or fragment.

```toml
[copy]
mode = "verify"
on_hand_edit = "skip_path"
```

An unknown key is an error that names it. Exit codes of `flynnos-copy copy`: 0 done, 3 content differs, 4 a hand edit was left alone, 5 push refused, 75 another copy is running.
