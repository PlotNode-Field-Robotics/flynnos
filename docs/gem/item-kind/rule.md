---
id: rule
kind: item-kind
summary: item kind `rule`
spec_hash: f0da7caecf881398
---

# rule

A rule (`RL-n`) is one short standing statement that agents follow, such as "never commit a secret". It is a Class 2 record: an agent can propose one, and it stays `proposed` until the owner confirms it.

Fields: `code`* (like `RULE-S-01`, unique, never changes), `group`* (W, D, C, S, H, A or T), `text`* (at most 300 characters), `strength`* (safety, must or should), `scope`* (`all`, `code`, `pm` or a project id), `decisions`* (the decisions it comes from), `sources`, `review_on` (never on a safety rule), `gotcha`, `prevented`, `state` (proposed, confirmed, live, retired), `goes_live` (on_confirm or on_switch), `confirmed_hash`, `confirm_note`, `label`, `retired_by`, `import_key`, `import_hash`.

Example: `{"op":"create","kind":"rule","fields":{"code":"RULE-S-99","group":"S","text":"Never print a key","strength":"safety","scope":"all","decisions":["F-001"]}}`

Why: rules in one place, with where each came from, so an agent can be held to them. This release only declares the record; the owner-only confirm step and the serving of rules in `brief` arrive in later packages, and until then no rule is served.
