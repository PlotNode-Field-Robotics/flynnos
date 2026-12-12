---
id: flynnosd owner add-category
kind: cli
summary: flynnosd owner add-category CODE LABEL
spec_hash: a6aa18b4b7492db7
---

# flynnosd owner add-category

Adds a top-level ticket category (an "area") as the owner. Agents may only add second-level ones (`area.sub`); the top level is the owner's (rule TK-010). The everyday way is the Portal's Categories page with Face ID (FT-685); this is the way from the box itself.

```
sudo flynnosd owner add-category saw "S.A.W."
sudo flynnosd owner add-category solar Solar
```

The running service does the write (it is the ledger's only writer); this command only asks it. The change is recorded in DISC as agent `owner` on the CLI channel, with session `cli:local-root:<random>`, so you can see how it was done. If the code is taken or malformed, nothing is written and the reason is printed.

The limit, plainly: the proof is "I am root on this box". Anyone who is root on ARCADE, including an agent's sudo account, can act as the owner this way. It is the interim stand-in until FLYNN KEY (Touch ID) exists, and a Touch ID proof will be recorded under a different proof kind, so the two can be told apart. It is never reachable over MCP or HTTP.

Why: the categories are the shelves tickets sit on, and only you decide the shelves.
