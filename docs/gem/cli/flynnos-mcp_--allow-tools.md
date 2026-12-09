---
id: flynnos-mcp --allow-tools
kind: cli
summary: flynnos-mcp flag --allow-tools LIST
spec_hash: 9ac424a183e54ff2
---

# flynnos-mcp --allow-tools

Makes a narrow door: the connection started with this flag may call only the tools listed (comma-separated). Use it in the forced command of an SSH key that a service uses, so the key can do its one job and nothing else, even if the service is broken into.

```
# PERISCOPE: link tickets and comment merges, nothing else
restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent periscope --read-only false --allow-tools brief,get,comment,plan,apply --allow-ops link"

# flynnos-copy's notify door: comment on the copy's ticket when a run fails
restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent copy-notify --read-only false --allow-tools brief,comment"
```

**Always start the line with `restrict`.** The list rides on the forced command, so it holds only while the key cannot reach the ledger service some other way. Without `restrict` a stolen key could forward a connection to the service's socket and leave the list out. `restrict` turns off port and socket forwarding, the shell and the rest, and `from="127.0.0.1"` keeps the key to this machine. As a second guard, the ledger service reads its own user's `authorized_keys`: a hello that names a narrow key's agent, or signs in with a narrow key, must carry that key's list exactly, or it is refused and logged.

- Any other tool is refused with `not_permitted` and a message saying what the door allows. The refusal happens in the ledger service before any handler runs, so nothing reaches TRON. It is logged like every refused call: one `mcp` line on the log feed with the tool, the agent and the code, never the arguments (`find {"queries":[{"view":"logs","filter":{"source":"mcp"}}]}`).
- `tools/list` shows only the allowed tools.
- Resources follow the tools: stored files and page views (`resources/read`) need `get`, and the orientation card needs `brief`.
- `apply` with `release_after` needs `release` in the list.
- With `plan` or `apply` in the list, [`--allow-ops`](flynnos-mcp_--allow-ops.md) is required: it names the op kinds their ops may carry.
- Every name must be a real tool, or the program will not start, and the flag may be given only once. That way a typo fails loudly instead of quietly shutting the door.
- The list belongs to this one connection. It travels to the shared ledger service in the hello, and the service confirms it enforces it. If a service is older and does not confirm, the client refuses to run, so a narrow door never silently opens wide. It cannot be used with `--hub`.

It narrows a door; it never widens one. `--read-only true` still refuses every write, and the key's `from=` and `restrict` options still apply (and are needed, above).
