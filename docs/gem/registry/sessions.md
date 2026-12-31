---
id: @sessions
kind: registry
summary: The sessions FlynnOS has seen, and what each one is doing
spec_hash: 03a1ed3ecf5e7957
---

# @sessions

Lists the sessions: one per chat or helper that called [brief](../mcp-tool/brief.md). It answers who is working, on what, and with which model.

## What comes back

`get {"ids":["@sessions"]}` (also `@sessions/live`) lists the live sessions and counts the others as `not_live`; `@sessions/all` adds the idle ones.

Each row has `id`, `agent`, `door`, `status`, `idle_s`, `briefs` and `writes`, and, when there is one, `cursor`, `focus` and `model_claimed` (self-reported, never checked). A session that holds claims lists the items in `holds`.

A session bound to a work order also has:

- `work`: the order, `CP-n`;
- `ticket`, `role`, `objective` (the first 120 characters) and `order_state`, from the order;
- `parent`: the session that issued it;
- `model_assigned`: the model the order assigned, with `model_mismatch` when the session claims another.

## On the receipts

A write by a bound session keeps `w`, the order. Its first committed write also keeps `card`: `s` (the session), `w`, `parent`, `model`, `model_src` (`claimed`, or `assigned` when it is the order's model), `rules_v`, `wake_v` and `brief` (a hash of the brief it was served). A refused write does not use the card up. A session with no order adds neither.

Each helper takes its own session. One that passes its parent's handle writes as the parent, under the parent's order and model.

## Example

```
get {"ids": ["@sessions"]}
```

## See also

- [brief](../mcp-tool/brief.md): where a session handle comes from
- [get](../mcp-tool/get.md): how registries are read
