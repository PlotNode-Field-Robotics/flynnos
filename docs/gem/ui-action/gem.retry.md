---
id: gem.retry
kind: ui-action
summary: Try loading the pages again (action gem.retry)
group: open
spec_hash: 724783a88388ec45
---

# gem.retry

`r` tries again to read the pages from ARCADE after a failure. The message says why it failed (no connector in `flynnos.toml`, the link was down, ARCADE too old to serve `@gem`).

Why: the link comes and goes; the viewer should not need reopening.
