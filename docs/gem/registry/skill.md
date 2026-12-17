---
id: @skill
kind: registry
summary: The procedures the owner confirmed: names, versions and their text
spec_hash: 1b4bd27f31c222cf
---

# @skill

The procedures (skills) the owner confirmed, read with plain `get`. It is the fallback every client has, with or without a skills extension.

## What comes back

- `get {"ids":["@skill"]}`: `procedures`, each with `name`, `version`, `digest`, `get` (the id to read it) and `loads` (`loads`, `agents`, `first`, `last`).
- `get {"ids":["@skill/<name>"]}`: the live version.
- `get {"ids":["@skill/<name>@sha256:<hex>"]}`: that exact version, live or retired. This is a pin.

A served version has `served: true`, `name`, `description`, `version`, `state`, `current` (is it the version served now), `digest`, `pin` (the id that loads exactly this version again), `record` (its `PRC-n` and `v`), `confirmed_by`, `focus_on`, `catalogues`, `files` (each with `path`, `sha256`, `size` and a `flynn://blob/...` `uri`) and `skill_md`, the text of `SKILL.md`. Text over `max_bytes` is cut and `text_truncated` and `text_more` say so.

`served: false` comes with a `reason`: no procedure has the name, none is live, no confirmed version has that digest, or the stored `SKILL.md` cannot be read. Every read checks that the record is live, the owner confirmed the digest and every file matches its hash. When several versions are live, the highest `version` is current.

Each load is recorded, with agent and connection, in a load record that survives a restart. A changed procedure is a retraction: a session that loaded the old current version is told in its next [brief](../mcp-tool/brief.md). `brief` with a `focus` also names the procedures whose `focus_on` matches that item.

Clients with the skills extension get the same procedures as `skills/list` (at most 99, only those whose `SKILL.md` says `flynnos-catalogue`), `skills/get` and `skill://` reads. Workers get none from a server: `flynnos-copy pin` writes them into a clone.

## Example

```
get {"ids": ["@skill"]}
get {"ids": ["@skill/work-ticket"]}
```

## See also

- [brief](../mcp-tool/brief.md): tells a session when a procedure it loaded changed
- [get](../mcp-tool/get.md): how a lookup list is read
- [orientation](../registry/orientation.md): how well sessions orient
- [flynnos-copy](../command/flynnos-copy.md): `pin` and `plugin-render` write confirmed procedures to disk
