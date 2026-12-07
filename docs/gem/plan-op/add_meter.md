---
id: add_meter
kind: plan-op
summary: plan/apply op `add_meter` (assets plugin)
spec_hash: 1cd1139e21fb0b3f
---

# add_meter

Adds a meter to an asset: a name, a unit and a kind.

`{"op":"add_meter","id":"AS-7","name":"odometer","unit":"mi","kind":"counter"}`

- A `counter` only goes up (odometer, runtime hours, cycles); a reading lower than the last one warns `meter_went_backwards` unless it says `reset: true`.
- A `gauge` goes up and down (volts, °C, %).
- A `text` meter (unit `text`) holds a fact: firmware version, hostname.

Units: mi, km, h, cycles, °C, %, V, kWh, text. It is an update of the asset's `meter_defs`, so it takes the asset's version (`expected_version`, else the current one). If the owner set the meter list, an agent adds a `reason` (KR-001).

Why: a reading must say which meter it belongs to, so a meter is declared once, with its unit, and every reading is checked against it (CLU `AS-004`).
