---
id: retire
kind: plan-op
summary: plan/apply op `retire` (records plugin)
spec_hash: 0f068a537658b477
---

# retire

Retire a rule, an instruction or a procedure version: it stops being served and what retired it is recorded. Only the owner can.

`{"op":"retire","id":"RL-4","by":"F-069.3"}`

A procedure may name the newer version that replaced it: `{"op":"retire","id":"PRC-2","by":"PRC-5"}`. For a procedure, `by` must exist: a version of the same name with a higher `version`, or a decision record. Only a live procedure is retired (void a proposal instead), and a retired one never comes back: a new version does. A retired procedure version is still loadable by its digest (`get @skill/<name>@sha256:<hex>`) for whoever pinned it.

An agent that tries gets `not_permitted`, and so does a plain `update` that sets `state` to `retired` (CLU `RC-001`). A retired record needs `retired_by` (CLU `RC-005`); an agent cannot void, close or retype it either (CLU `RC-008`).

Why: a rule leaves the brief only by a decision Flynn made, never because an agent tidied up (F-061.1).
