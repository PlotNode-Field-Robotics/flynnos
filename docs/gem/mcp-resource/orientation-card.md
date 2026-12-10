---
id: orientation-card
kind: mcp-resource
summary: The signed orientation card, the same document as get @card
spec_hash: b1f48a503447dca8
---

# orientation-card

`flynn://orientation/card`: the signed anchor card as JSON text, the same document `get @card` returns. It is short (goal, cursor, top rules, current checkpoint, whether it is safe to act) so it can be kept verbatim when a long chat is compacted. Add `?session=<handle>` to bind it to one of your own sessions; a handle that is not yours gives a card with no session.

Read-only. It needs the same scope as `brief`, and a narrow door that allows `brief` lets it through.

Example: `resources/read {"uri":"flynn://orientation/card?session=s-1-ab12"}`.

Why: a client can pull the card without spending a tool call, and a signature lets anyone check the card was not edited on the way.
