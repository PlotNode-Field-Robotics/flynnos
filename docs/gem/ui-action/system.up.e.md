---
id: system.up.e
kind: ui-action
summary: System: details of Up line 2 (action system.up.e)
group: open
spec_hash: bb6f37b1a4427e9c
---

# system.up.e

`E` (Shift+e) opens the details of line 2 of the Up list: the state and why, the latency, the version, when it was last checked, last seen and last changed, and the `get @health/<id>` that reads the same thing.

Example: With the System pane focused, the line `E ● HA Yellow · Up · 18 ms · just now` opens with `E`.

Why: The Up list is one line per thing, worst first, and the letter in front of a line is the key to its details. The plain letters were all taken, so the keys are capitals.
