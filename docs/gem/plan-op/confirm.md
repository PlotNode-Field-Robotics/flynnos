---
id: confirm
kind: plan-op
summary: plan/apply op `confirm` (assets plugin)
spec_hash: 5e44b57f6d5a9f9e
---

# confirm

Marks an asset as confirmed: it is real and its details are right. It then shows in plain reads and leaves the brief's `review`.

`{"op":"confirm","id":"AS-12"}`

Anyone but the owner may confirm only an asset whose own assessment is 0.9 or more (CLU `AS-002`, F-012 #4); below that it waits for the owner. The owner confirms many at once with a core update: `{"op":"update","where":{"kinds":["asset"],"filter":{"confirm":"unconfirmed"}},"all":true,"set":{"confirm":"confirmed"}}`.

The assessment must have been written by the owner, an agent or a person; a connector can never assess or confirm (CLU `AS-007`).

Why: Claude suggests assets but never makes one count quietly (F-008).
