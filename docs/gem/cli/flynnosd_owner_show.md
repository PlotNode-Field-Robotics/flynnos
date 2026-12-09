---
id: flynnosd owner show
kind: cli
summary: flynnosd owner show ID
spec_hash: c4a33aae6ede4bb8
---

# flynnosd owner show

Prints one procedure as you would confirm it, read straight from the service on this box: its state, name, version, who proposed it, what work the brief names it for, every file with its size and hash, the front-matter keys of its `SKILL.md`, the whole `SKILL.md` text, and its digest.

```
sudo flynnosd owner show PRC-3
sudo flynnosd owner confirm PRC-3 sha256:<the digest it printed>
```

If the `SKILL.md` sets `allowed-tools` (asks to run tools without asking), a `!!!` line says so above the text: read that part before you confirm. A `!!!` line also shows when the file fails the check or the record's digest is not its own. Control characters in the text are shown as `?`.

The proof is the same as `owner confirm`: being root on this box, until FLYNN KEY (Touch ID) exists. It only reads. Never reachable over MCP or HTTP.

Why: the digest you confirm is the one you read, so an agent cannot get a yes for something other than what you saw (F-061.1).
