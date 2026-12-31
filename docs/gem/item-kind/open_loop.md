---
id: open_loop
kind: item-kind
summary: Something owed that nobody has finished, such as a reply to wait for or a thing to check
spec_hash: 7db346a4247957cb
---

# open_loop

An open loop (`OL-n`) is something owed that nobody has finished: a question to answer, a thing to check, a reply to wait for. Promises made in a chat are lost when the chat ends, and a loop keeps them where the next session will see them. Agents do not open new loops (RL-93): something owed is a ticket. Make a `question` only when the owner asks for one.

## Fields

| Field | What goes in it |
|---|---|
| `text` | Required. What is owed, up to 300 characters. |
| `owes` | Who owes it: `owner`, `agent:<name>` or a short note, up to 80 characters |
| `from_session` | The session that opened it, up to 48 characters |
| `item` | The record it is about, such as a ticket, asset, place, project, decision, rule or procedure. Any record except a status update. |
| `due` | When it is due, a date or a date with a time and offset |
| `state` | `open` (the default), `closed` or `handed_back` |
| `closed_note` | How it ended, up to 300 characters |

`close_loop` closes an open loop and can take a `note` of up to 300 characters, which becomes `closed_note`. Only an open loop can be closed. The Portal lists only loops that are still `open`, and the brief shows an agent the open loops it owes (`owes` is `agent:` and its name) or opened.

## Example

```
{"op":"create","kind":"open_loop","fields":{"text":"Check the charger after the storm","owes":"owner","due":"2026-12-20"}}
```

## See also

- [handoff](../item-kind/handoff.md): work passed to the next session
- [checkpoint](../item-kind/checkpoint.md): where things stand
- [close_loop](../plan-op/close_loop.md): close a loop
- [loops](../web-screen/loops.md): where the open ones are listed
