---
id: logs
kind: ui-lens
summary: UI lens `logs`
spec_hash: 36922891c11fe437
---

# logs

The LOGS panel (I/O TOWER): the newest log lines from the box, info and above by default, with the level and source of each. `l` focuses it, `z` gives it the whole screen. The lines are read through `find` with `view: logs`; secrets are masked before they leave the box.

Why: when something looks wrong, the reason is usually already in the feed.
