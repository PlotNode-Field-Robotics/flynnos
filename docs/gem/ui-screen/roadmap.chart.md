---
id: roadmap.chart
kind: ui-screen
summary: PROJECTS · roadmap (screen roadmap.chart)
spec_hash: 7c103fc6ceca7801
---

# roadmap.chart

The roadmap chart, a full-body pop-up. The project name is large at the top over a dotted grid. The stages are boxes in flow order, left to right then top to bottom, with a line and arrow for each dependency. The bottom shows the legend.

- **Shape** is the kind: square corners software, slanted corners hardware, rounded firmware.
- **Border colour** is the status: in design, ready, in progress (pulses gently), waiting (an earlier stage is not done: automatic), blocked (red), done, deferred.
- **The coloured share of the border** is the progress by step effort; the rest is dim. `x/y` in the corner counts steps done.
- **Line weight** (light, heavy, double) is the effort.

```
P        open it          q        close
h j k l  move             enter    open the stage
g g  G   first, last      [ ]      other project
f        letters          r        read again
```

In the stage pop-up (`enter`): the goal, the exit requirements, `DEPENDS ON` and `UNLOCKS` chips (`f` then a letter jumps to that stage), and the steps; `j k` move through the steps and the side column shows what the step tracks. `q` closes it.

Why: a roadmap you read at a glance, with the detail one key away.
