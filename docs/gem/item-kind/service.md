---
id: service
kind: item-kind
summary: item kind `service`
spec_hash: 70f066c2bc1eac7e
---

# service

A service (`SV-n`) is an outside service the system relies on, with what it costs and the limit to watch.

Fields: `name`*, `provider`, `url`, `plan` (free, paid or none), `limit_note`, `tags`.

Example: `{"op":"create","kind":"service","fields":{"name":"Example hosting","plan":"free","limit_note":"100 builds a month"}}`

Why: everything is meant to stay inside free tiers, so each service's limit is written down where it can be watched.
