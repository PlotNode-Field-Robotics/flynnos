---
id: record_meter
kind: plan-op
summary: plan/apply op `record_meter` (assets plugin)
spec_hash: 460aaec8bdf5f2f2
---

# record_meter

Records one meter reading of an asset.

`apply {"ops":[{"op":"record_meter","asset":"AS-7","meter":"odometer","value":104230}],"idempotency_key":"k-..."}`

Optional: `unit` (defaults to the meter's), `at`, `source` (default manual), `note`, `blob` (a photo of the dial), `confidence`, `reset` (a counter started again), `corrects` (the reading this one fixes; it takes that reading's `at` unless it gives its own).

The default source is `manual` for the owner, a person or an agent, and `device` for a connector; a connector can never send `manual` (CLU `AS-004`). `at` may not be more than 5 minutes ahead of now. Correcting a reading the owner made needs a `reason` (CLU `AS-008`).

It is merge-safe: up to 200 readings go to `apply` in one call with no plan. A counter going down warns `meter_went_backwards`. The meter must exist (`add_meter` first) and the value must fit it (CLU `AS-004`).

Why (F-012 #1): readings only append and cannot conflict, so recording them must be one cheap call.
