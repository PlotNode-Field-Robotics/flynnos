---
id: @skill
kind: registry
summary: `get` registry @skill
spec_hash: 22dcec55e2f6d16a
---

# @skill

The procedures (skills) the owner confirmed, read with plain `get`: the fallback every client has, with or without a skills extension.

```
get {"ids": ["@skill"]}                                the names, versions and digests served now
get {"ids": ["@skill/work-ticket"]}                    the live version
get {"ids": ["@skill/work-ticket@sha256:<hex>"]}       that exact version (a pin), live or retired
```

The fields of a served version: `served` true, `name`, `description` (from the front matter), `version`, `state`, `current` (whether it is the version served now), `digest`, `pin` (the id to load exactly this version again), `record` (its `PRC-n` and `v`), `confirmed_by`, `files` (each `path`, `sha256`, `size` and `uri`, a `flynn://blob/...` link for `resources/read`) and `skill_md`, the text of `SKILL.md`. Text over `max_bytes` is cut: `text_truncated` and `text_more` say so.

`served` false comes with a `reason`: no procedure has the name, none is live, no confirmed version has that digest, or the stored `SKILL.md` cannot be read or does not pass the Agent Skills check.

What is served is checked on every read: the record is live (retired too, for a pin), its digest is the digest of its files, the owner wrote its `confirmed_hash` and it equals the digest, and `SKILL.md`'s bytes match their sha256. When several versions are live, the highest `version` is the current one.

Every load is recorded: the session's read log keeps the record and version it loaded, and the log feed gets one `procedure loaded` line (name, digest, agent, session).

`brief` with a `focus` names the procedures whose `focus_on` matches the focus item's kind or one of its tags, as `focus.procedures` (name, version, digest and the `get` id).

Why: every Claude follows the same current procedure wherever it runs (F-061.1).
