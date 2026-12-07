---
id: system.up.q
kind: ui-action
summary: System: details of Up line 5 (action system.up.q)
group: open
spec_hash: 323329d8ee6d75d8
---

# system.up.q

`Q` (Shift+q) opens the details of line 5 of the Up list: the state and why, the latency, the version, when it was last checked, last seen and last changed, and the `get @health/<id>` that reads the same thing.

Example: With the System pane focused, the line `Q ● HA Yellow · Up · 18 ms · just now` opens with `Q`.

Why: The Up list is one line per thing, worst first, and the letter in front of a line is the key to its details. The plain letters were all taken, so the keys are capitals.
