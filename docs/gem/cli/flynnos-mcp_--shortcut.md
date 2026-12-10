---
id: flynnos-mcp --shortcut
kind: cli
summary: flynnos-mcp flag --shortcut card|capture
spec_hash: e3d00a9f3bc18552
---

# flynnos-mcp --shortcut

Makes an iPhone Shortcut's door. A Shortcut runs one fixed command over SSH ("Run Script Over SSH"), and the key it signs in with is pinned to one verb in `authorized_keys`. There are two verbs, each with its own key, its own agent name and its own narrow door (see [`--allow-tools`](flynnos-mcp_--allow-tools.md)):

```
# Orient Claude: print the signed card, nothing else (a read)
restrict,from="<phone-network>",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent phone-card --shortcut card" <public key line from the phone>

# Capture: file one line of text as one capture, print its id
restrict,from="<phone-network>",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent phone-capture --shortcut capture" <a different public key line>
```

- **`card`** prints the orientation card document as one JSON line (the card, the id of the key that signed it and its public half) and nothing else. The connection is read-only and its door allows only `brief`, so it cannot write. The Shortcut hands the line to Ask Claude.
- **`capture`** reads one line of plain text from the Shortcut's input (at most 200 characters, about 800 bytes read), files it as one capture through TRON under its own agent name (`phone-capture`), and prints the new id and nothing else. Its door allows only `apply` with the op `capture`. A second line, a control or direction character, bytes that are not text, an empty line or too much input are refused (exit code 2, one line on stderr, nothing filed). The same line sent again the same UTC day (a retry) files once and prints the same id; the same words on another day are a new capture.
- The verb is fixed by the forced command. The program reads `SSH_ORIGINAL_COMMAND` only to check it: empty or exactly the verb passes, anything else is refused before the ledger is touched. It is never an argument. There is no shell and no other tool.
- Give the flag with `--data` and `--agent NAME`. It takes no other option (`--http`, `--hub`, `--allow-tools`, `--blobs` and the rest are refused); `--session`, `--time-zone` and `--read-only true` are accepted.
- Pin each key to its agent in `[service.sextant.ssh_keys]` of `flynnos.toml` (`phone-card = "SHA256:..."`, `phone-capture = "SHA256:..."`) with `flynnos apply`, never by Claude writing `flynnos.toml` directly. Always start the line with `restrict` (`flynnos bridge doctor` warns when a shortcut key's line lacks it).

Exit codes: 0 done; 2 refused before anything was connected (bad input, a verb this key does not run); 1 the service could not do it.

Why: a phone should be able to orient Claude and drop a thought into FlynnOS with one tap, and a stolen phone key should be able to do no more than that. The full steps are in `docs/runbooks/iphone-shortcuts/SKILL.md`.
