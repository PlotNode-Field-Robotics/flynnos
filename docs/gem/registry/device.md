---
id: @device
kind: registry
summary: `get` registry @device
spec_hash: 517e2071e4dea982
---

# @device

`get @device/<id>` shows one device: its settings (never credentials), its doors, and its ops with their risk classes. `@device/<id>/ops` lists the ops and `@device/<id>/ops/<op>` shows one op's arguments, risk class, rate limit and whether it can be undone.

```
get {"ids": ["@device/nuc/ops/host.service.restart"]}
```

On ARCADE, `get @device/arcade/ops` lists the narrow tools for the box itself: `arcade.logs.tail`, `arcade.service.status`, `arcade.deploy.status` (reads) and `arcade.backup.now` (a write: plan, then apply).

Why: an agent should read what an op does, and how risky it is, before planning it. Needs the `devices:read` scope.
