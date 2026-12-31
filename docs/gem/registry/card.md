---
id: @card
kind: registry
summary: The short signed card: the goal, the top rules, the last checkpoint and whether it is safe to act
spec_hash: 8f84ab4fb9a89636
---

# @card

A very short summary of where things stand, made to be kept word for word when a long chat is shortened. It is signed, so anyone can check that nobody edited it.

## What comes back

The goal, your session and agent name, the focus if one is set, the top rules, the current checkpoint, a marker saying how far the history had got, the time it was made and `safe`: `yes`, `partial` or `no`. Without a signing key the card is unsigned.

## Example

```
get {"ids":["@card"]}
```

## See also

- [agent resources](../guide/agent_resources.md): the same card as a resource
- [brief](../mcp-tool/brief.md): the full start of a session
