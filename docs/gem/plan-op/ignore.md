---
id: ignore
kind: plan-op
summary: plan/apply op `ignore` (assets plugin)
spec_hash: 50ec7fcadd54728d
---

# ignore

Marks an asset as ignored: not something to track (a guest's phone seen once on the network). It stays stored and stays out of plain reads.

`{"op":"ignore","id":"AS-20","reason":"a guest device, seen once"}`

An agent must give a reason; the owner need not. CLU `AS-006` holds this for every op, so a plain `update` setting `confirm` to `ignored` needs the reason too. Bring one back with `{"op":"update","id":"AS-20","expected_version":"v:3","set":{"confirm":"unconfirmed"}}`.

Why: imports bring in noise. Ignoring keeps the record (so a re-import does not make it again) without cluttering lists.
