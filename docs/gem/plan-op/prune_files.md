---
id: prune_files
kind: plan-op
summary: plan/apply op `prune_files` (codex plugin)
spec_hash: d2c31ea12c2e62b9
---

# prune_files

Detach the old versions of large files: a file of 1 MiB or more keeps its newest 5 versions (the same filename attached again is a new version); smaller files keep every version. The blob store then frees the bytes after its grace period.

`{"op":"prune_files","id":"CDX-3"}`

`get CDX-3` shows each file's `prunable` links in `computed.files`. Refused when there is nothing to prune.

Why: F-041 keeps the last 5 versions of each large file so the disk does not fill. Nothing prunes by itself yet; run this op.

The parts of a words article (Flynn's own words, stored in pieces) are never pruned, and only the owner can detach one (CLU `CDX-010`).
