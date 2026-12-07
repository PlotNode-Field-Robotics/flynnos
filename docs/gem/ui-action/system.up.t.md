---
id: system.up.t
kind: ui-action
summary: System: details of Up line 6 (action system.up.t)
group: open
spec_hash: bab4fb446fe07797
---

# system.up.t

`T` (Shift+t) opens the details of line 6 of the Up list: the state and why, the latency, the version, when it was last checked, last seen and last changed, and the `get @health/<id>` that reads the same thing.

Example: With the System pane focused, the line `T ● HA Yellow · Up · 18 ms · just now` opens with `T`.

Why: The Up list is one line per thing, worst first, and the letter in front of a line is the key to its details. The plain letters were all taken, so the keys are capitals.
