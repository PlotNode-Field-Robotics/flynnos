---
id: rollback_article
kind: plan-op
summary: plan/apply op `rollback_article` (codex plugin)
spec_hash: ef0aa6f46dc2b439
---

# rollback_article

Make an article read as it did at an earlier version. This is a new version on top; the versions between stay in history.

`{"op":"rollback_article","id":"CDX-3","to":2,"expected_version":"v:5"}`

Refused when `to` is not a version of the article, when it already reads that way, or when `expected_version` is stale. Tags, notes, claims and every other field go back too; files are not touched (they have their own versions).

Why: Flynn or Claude can undo a bad edit without losing anything (F-041 #1).
