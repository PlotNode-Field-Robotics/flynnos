---
id: reading
kind: item-kind
summary: item kind `reading`
spec_hash: a1d9cd2a31aba191
---

# reading

A reading (`RD-n`) is one meter reading or one location reading of an asset. It is append-only: once written it is never edited or deleted (CLU `AS-003`). A wrong reading is fixed by a new one that names it in `corrects`; reads then skip the old one, and history keeps both.

Fields: `asset`, `meter` (one of the asset's meters, or `@location`), `value` (a number, or text for a text meter), `unit`, `at` (when it was read; default when recorded), `source` (`type` manual, ha, saw, victron, photo, radio, import or device, plus `ref`, `receiver`, `rssi_dbm`, `snr_db`), and for a location `place` and/or `gps` (sensitive). Optional: `note`, `blob` (a photo of the dial), `confidence`, `corrects`, `reset` (a counter started from zero).

Readings cannot conflict with anything, so they go in one call without a plan: `apply {"ops":[{"op":"record_meter",...}]}`. Plain `find`s leave readings out; `find {"kinds":["reading"],"filter":{"asset":"AS-7"}}` lists an asset's readings.

Why: meters are history. Keeping every reading, and fixing mistakes with new ones, means a series due "every 5,000 miles" and an audit both read the same facts.
