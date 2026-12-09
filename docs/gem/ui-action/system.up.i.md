---
id: system.up.i
kind: ui-action
summary: System: details of Up line 3 (action system.up.i)
group: open
spec_hash: b05d5a20478f922a
---

# system.up.i

`I` (Shift+i) opens the details of line 3 of the Up list: the state and why, the latency, the version, when it was last checked, last seen and last changed, and the `get @health/<id>` that reads the same thing.

Example: With the System pane focused, the line `I ● HA Yellow · Up · 18 ms · just now` opens with `I`.

Why: The Up list is one line per thing, worst first, and the letter in front of a line is the key to its details. The plain letters were all taken, so the keys are capitals.
