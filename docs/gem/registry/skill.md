---
id: @skill
kind: registry
summary: `get` registry @skill
spec_hash: 1b4bd27f31c222cf
---

# @skill

The procedures (skills) the owner confirmed, read with plain `get`: the fallback every client has, with or without a skills extension.

```
get {"ids": ["@skill"]}                                the names, versions and digests served now
get {"ids": ["@skill/work-ticket"]}                    the live version
get {"ids": ["@skill/work-ticket@sha256:<hex>"]}       that exact version (a pin), live or retired
```

The fields of a served version: `served` true, `name`, `description` (from the front matter), `version`, `state`, `current` (whether it is the version served now), `digest`, `pin` (the id to load exactly this version again), `record` (its `PRC-n` and `v`), `confirmed_by`, `focus_on`, `catalogues` (from the front matter; empty for a runbook), `files` (each `path`, `sha256`, `size` and `uri`, a `flynn://blob/...` link for `resources/read`) and `skill_md`, the text of `SKILL.md`. Text over `max_bytes` is cut: `text_truncated` and `text_more` say so.

`served` false comes with a `reason`: no procedure has the name, none is live, no confirmed version has that digest, or the stored `SKILL.md` cannot be read or does not pass the Agent Skills check.

What is served is checked on every read: the record is live (retired too, for a pin), its digest is the digest of its files, the owner wrote its `confirmed_hash` and it equals the digest, and `SKILL.md`'s bytes match their sha256. When several versions are live, the highest `version` is the current one.

Every load is recorded: the session's read log keeps the record and version it loaded, the log feed gets one `procedure loaded` line (name, digest, agent, session), and the procedure-load record beside the ledger (`procedure-loads.jsonl` in the sextant folder, format `procedure-loads/1`) keeps which agent and connection loaded which digest, first and last. It survives a restart. The `@skill` list shows each current version's `loads` (distinct agent and connection pairs, agents, first and last load).

A changed procedure is a retraction. A session that loaded the version that was current is told in its next `brief`, once per change, when another version becomes current or none is live any more: the row names the record it loaded, `changed` is `current`, and `is` names the version to load now. Ack it like any other retraction. A session that asked for an older version by its pin, or that has loaded the current version too, is not told. The load record is compacted when it passes 16 MiB, keeping totals and 30 days of sessions.

`brief` with a `focus` names the procedures whose `focus_on` matches the focus item's kind or one of its tags, as `focus.procedures` (name, version, digest and the `get` id).

Clients with the skills extension (`io.modelcontextprotocol/skills`, declared on both protocol eras: `server/discover` on MCP 2026-07-28 and `initialize` before it) get the same procedures natively. The catalogue rules below are safe defaults suggested by the agent that built this, not Flynn's decisions; they fail closed until he decides:

- `skills/list` shows each key its catalogue: `desk-a` and `desk-b` the desk catalogue, `code`, `hook` and `runner` the worker catalogue. Any other key (the phone, a remote connector, anything not mapped) gets nothing from the extension: no list, no `skills/get`, no `skill://` read. At most 99 are listed.
- A procedure is in a catalogue only when its `SKILL.md` says so: `metadata:` with the direct child `flynnos-catalogue: desk`, `worker` or `desk worker`. Without that line (or with `runbook`) it is a runbook: in no list, loaded by URI. `owner show` prints the effective catalogue.
- `skills/get {"uri": "skill://<name>/SKILL.md"}` loads any current procedure, listed or not, for a key with a catalogue, so `brief` can point at a runbook by URI. It counts as a load. It carries no session handle, so it is also recorded on this connection's live sessions, marked as inferred: their next `brief` gets the retraction when the version changes, but an inferred load never counts as that session having loaded the current version itself, so it never hides a retraction.
- Each entry carries the manifest: every file's `skill://<name>/<path>` URI, `sha256:` digest and size, which the client checks; `_meta` has the FlynnOS `io.flynnos/digest`, `version` and `record`. `resources/read` of a `skill://` URI returns that file of the current version as text.
- Plain `get @skill...` is unchanged: any reader gets it. Whether it should follow the catalogues too is open for Flynn.

Workers (`claude -p`, the Agent SDK, CI) get no skills from a server: `flynnos-copy pin` writes the current worker-catalogue versions (or the ones it is named) into a clone's `.claude/skills` and `flynnos-copy pin-verify` checks them before the worker starts, against the launcher's expected digests or the server.

Why: every Claude follows the same current procedure wherever it runs (F-061.1).
