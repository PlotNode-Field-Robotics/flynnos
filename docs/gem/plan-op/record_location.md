---
id: record_location
kind: plan-op
summary: plan/apply op `record_location` (assets plugin)
spec_hash: 4398b23d3c37c032
---

# record_location

Records where a radio, a photo or a device says an asset is.

`{"op":"record_location","asset":"AS-7","place":"PL-3","confidence":0.6,"source":{"type":"radio","receiver":"AS-3","rssi_dbm":-87,"snr_db":7.5}}`

Source `manual` is refused here: a manual location is `locate`. It needs a `source` and a `place`, a `gps` fix (sensitive), or both. The `receiver` must be a live asset. It is merge-safe, so it may go to `apply` without a plan. See `locate` for how readings decide the asset's location; a GPS fix with no place never moves it.

Why (F-010): location from ESP32, LoRa, Meshtastic and BLE is recorded like any reading, with where it came from, so the rule can weigh it.
