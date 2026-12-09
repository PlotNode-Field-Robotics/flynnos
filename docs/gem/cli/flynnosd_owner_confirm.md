---
id: flynnosd owner confirm
kind: cli
summary: flynnosd owner confirm ID [DIGEST]
spec_hash: 45c8f6733d3476c9
---

# flynnosd owner confirm

Confirms one proposed rule, instruction or procedure as the owner. A procedure needs its digest: run `sudo flynnosd owner show PRC-3` first, read what it prints, and copy the digest from its last line. Without the digest the confirm is refused, and it is refused too if the procedure's name, version, focus or files give another one.

```
sudo flynnosd owner confirm RL-12
sudo flynnosd owner confirm PRC-3 sha256:<digest>
```

It is the same as `owner apply` with `[{"op":"confirm","id":"PRC-3","digest":"sha256:<digest>"}]`. A rule or instruction goes live (or waits for its switch) with the hash of its content; a procedure goes live with its digest as `confirmed_hash` and `confirmed_by` naming this proof's session, and `get @skill/<name>` serves it from then on.

A confirm is undone by retiring: `sudo flynnosd owner apply` with `[{"op":"retire","id":"PRC-3","by":"F-<decision>"}]` (or the newer version's `PRC-n`). It stops being served at once and never comes back; a fix is a new version.

The proof and its limit are those of `owner apply`: being root on this box, until FLYNN KEY (Touch ID) exists. Never reachable over MCP or HTTP.

Why: a procedure goes live only on Flynn's yes, and the yes names exactly what he read (F-061.1).
