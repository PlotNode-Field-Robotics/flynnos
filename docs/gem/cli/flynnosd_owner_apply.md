---
id: flynnosd owner apply
kind: cli
summary: flynnosd owner apply FILE
spec_hash: dcbb8695a73de87f
---

# flynnosd owner apply

Plans and applies a file of ops as the owner, in one all-or-nothing batch. The file is a JSON list of ops, or `{"ops": [...]}` as the MCP `plan` tool takes.

```
sudo flynnosd owner apply ops.json
```

with `ops.json` such as:

```
[{"op":"add_category","code":"home","label":"Home"},
 {"op":"add_category","code":"life","label":"Life"}]
```

The rules (CLU) still judge every op; being the owner only lifts the owner-only ones. Same recording and same limit as `owner add-category`.

The limit, plainly: the proof is "I am root on this box". Anyone who is root on ARCADE, including an agent's sudo account, can act as the owner this way. It is the interim stand-in until FLYNN KEY (Touch ID) exists, and a Touch ID proof will be recorded under a different proof kind, so the two can be told apart. It is never reachable over MCP or HTTP.

Why: one door for anything only the owner may do, without a second tool per op.
