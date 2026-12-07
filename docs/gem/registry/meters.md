---
id: @meters
kind: registry
summary: `get` registry @meters
spec_hash: 6610d25edd1438b3
---

# @meters

`get @meters` lists every asset's meters with the latest value, plus the units, meter kinds and reading sources, the location rule's numbers and the confidence a non-owner needs to confirm.

`get {"ids":["@meters"]}` gives `{units, kinds, sources, location:{meter, rule, min_confidence, streak, window_min}, auto_confirm_min, meters:[{asset, name, unit, kind, latest}]}`.

Why: one read tells an agent what can be recorded and how, before it records anything.
