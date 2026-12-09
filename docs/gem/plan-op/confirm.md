---
id: confirm
kind: plan-op
summary: plan/apply op `confirm` (assets plugin)
spec_hash: 288f9a053e6eccce
---

# confirm

Two plugins use this op name.

**Assets.** Marks an asset as confirmed: it is real and its details are right. It then shows in plain reads and leaves the brief's `review`.

`{"op":"confirm","id":"AS-12"}`

Anyone but the owner may confirm only an asset whose own assessment is 0.9 or more (CLU `AS-002`, F-012 #4); below that it waits for the owner. The owner confirms many at once with a core update: `{"op":"update","where":{"kinds":["asset"],"filter":{"confirm":"unconfirmed"}},"all":true,"set":{"confirm":"confirmed"}}`.

The assessment must have been written by the owner, an agent or a person; a connector can never assess or confirm (CLU `AS-007`).

**Records (rules and instructions).** Only the owner confirms a proposed rule or instruction. It becomes `live` (or `confirmed` when it goes live at the switch), gets `confirmed_hash` (`c-` and 8 hex of its content) and the label `owner_confirmed`, and may quote the owner's yes in `note`.

`{"op":"confirm","id":"RL-12","note":"chat: \"yes\""}`

An agent gets `not_permitted`, and so does a plain `update` that sets `state` or `confirmed_hash` (CLU `RC-001`, `RC-003`). Editing a confirmed record puts it back to proposed (`RC-002`); a safety rule changes only by the owner (`RC-007`).

Why: Claude suggests assets and rules but never makes one count quietly (F-008, F-061.1).
