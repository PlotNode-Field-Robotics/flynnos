---
id: system.up.b
kind: ui-action
summary: System: details of Up line 1 (action system.up.b)
group: open
spec_hash: 4bef0ba1702e9831
---

# system.up.b

`B` (Shift+b) opens the details of line 1 of the Up list: the state and why, the latency, the version, when it was last checked, last seen and last changed, and the `get @health/<id>` that reads the same thing.

Example: With the System pane focused, the line `B ● HA Yellow · Up · 18 ms · just now` opens with `B`.

Why: The Up list is one line per thing, worst first, and the letter in front of a line is the key to its details. The plain letters were all taken, so the keys are capitals.
