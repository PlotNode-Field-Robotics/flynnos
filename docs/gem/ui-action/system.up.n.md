---
id: system.up.n
kind: ui-action
summary: System: details of Up line 4 (action system.up.n)
group: open
spec_hash: 32dfad8c44d589b1
---

# system.up.n

`N` (Shift+n) opens the details of line 4 of the Up list: the state and why, the latency, the version, when it was last checked, last seen and last changed, and the `get @health/<id>` that reads the same thing.

Example: With the System pane focused, the line `N ● HA Yellow · Up · 18 ms · just now` opens with `N`.

Why: The Up list is one line per thing, worst first, and the letter in front of a line is the key to its details. The plain letters were all taken, so the keys are capitals.
