---
id: flynnosd.sextant.peers_window_min
kind: config-key
summary: flynnosd config key `sextant.peers_window_min`
spec_hash: 602fea249825042d
---

# flynnosd.sextant.peers_window_min

`[sextant] peers_window_min` is how many minutes of quiet make another session drop out of the `others` line of `brief`. 1 to 30, default 30 (a session is never awake past 30 minutes). Rows are the most recently heard first, at most 8.

```toml
[sextant]
peers_window_min = 30
```
