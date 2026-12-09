---
id: flynnosd.sextant.periscope_state
kind: config-key
summary: flynnosd config key `sextant.periscope_state`
spec_hash: e5f1eef5c6be2392
---

# flynnosd.sextant.periscope_state

`[sextant] periscope_state` is the absolute path of PERISCOPE's `state.json`. When it is set and the file is readable, `brief` shows a `github` block: what happened on GitHub since that session's last brief, main's red workflows, the run queue and the open pull requests. Absent (the default) means no block. A missing or broken file simply leaves the block out; a path that is not absolute is refused.

```toml
[sextant]
periscope_state = "/var/lib/flynnos/periscope/state.json"
```

The file is written by `flynnos-periscope run`, so agents read GitHub through `brief` and never call GitHub themselves.
