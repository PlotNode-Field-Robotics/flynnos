---
id: system
kind: ui-lens
summary: UI lens `system`
spec_hash: 36f1603b1001b6e1
---

# system

The System lens: fills the System pane with the box's vitals and, under them, the Up list: one line per checked thing, worst first (`B ● HA Yellow · Up · 18 ms · just now`). The capital letter in front of a line opens its details. The list shows up to 16 lines, but only the first 8 get a key letter (`B E I N Q T U Y`); the other 8 are shown without one, and `get @health` reads every line.

Example: Its actions are listed in the palette (`cmd-k`) when its pane is focused.

Why: A lens is one pane's code; GEM lists what each one registers so none can add a key without a page.
