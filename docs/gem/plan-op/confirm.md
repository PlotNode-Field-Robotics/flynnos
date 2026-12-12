---
id: confirm
kind: plan-op
summary: plan/apply op `confirm` (assets plugin)
spec_hash: 70c1245aa3c4ce70
---

# confirm

Two plugins use this op name.

**Assets.** Marks an asset as confirmed: it is real and its details are right. It then shows in plain reads and leaves the brief's `review`.

`{"op":"confirm","id":"AS-12"}`

Anyone but the owner may confirm only an asset whose own assessment is 0.9 or more (CLU `AS-002`, F-012 #4); below that it waits for the owner. The owner confirms many at once with a core update: `{"op":"update","where":{"kinds":["asset"],"filter":{"confirm":"unconfirmed"}},"all":true,"set":{"confirm":"confirmed"}}`.

The assessment must have been written by the owner, an agent or a person; a connector can never assess or confirm (CLU `AS-007`).

On the Portal a signed-in session is a person, not the owner, so it too waits below 0.9. A fresh passkey check (Face ID / Touch ID) for that one confirm counts as Flynn (FT-466): the Portal plans it on `/api/v1/owner/begin`, asks for the passkey with the challenge bound to that plan, and applies it on `/api/v1/owner/finish` as the owner on the web. The check lives five minutes, works once, and approves only the plan it was made for. The write records role `owner`, channel `web` and the passkey's short id (never its credential id). One step-up approves exactly one op, and its challenge is tied to that plan's id, so it cannot apply another plan, even an identical one. That step-up can run only this `confirm` of an asset, `undo` of a change an agent made, and adding, hiding or showing a top-level ticket category (`add_category`, `archive_category`, `unarchive_category`, FT-685); every other op, including the records `confirm`, and any list of more than one op, is refused (`not_permitted`).

**Records (rules and instructions).** Only the owner confirms a proposed rule or instruction. It becomes `live` (or `confirmed` when it goes live at the switch), gets `confirmed_hash` (`c-` and 8 hex of its content) and the label `owner_confirmed`, and may quote the owner's yes in `note`.

`{"op":"confirm","id":"RL-12","note":"chat: \"yes\""}`

An agent gets `not_permitted`, and so does a plain `update` that sets `state` or `confirmed_hash` (CLU `RC-001`, `RC-003`). Editing a confirmed record puts it back to proposed (`RC-002`); a safety rule changes only by the owner (`RC-007`).

**Records (procedures).** Only the owner confirms a proposed procedure version. It becomes `live`, `confirmed_hash` gets its full manifest digest and `confirmed_by` the owner's proof session. `digest` is required, copied from `sudo flynnosd owner show PRC-3`, so you confirm exactly what you read: without it the confirm is refused, and a different one is refused as a digest mismatch (`conflict`). The digest covers the name, version, focus and files. To undo a confirm, retire the version (`retire`); it is never made live again. A live version never changes (`RC-032`); a change is a new version.

`{"op":"confirm","id":"PRC-3","digest":"sha256:<hex>"}`, or `sudo flynnosd owner confirm PRC-3 sha256:<hex>`.

Why: Claude suggests assets, rules and procedures but never makes one count quietly (F-008, F-061.1).
