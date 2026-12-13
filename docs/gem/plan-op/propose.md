---
id: propose
kind: plan-op
summary: Propose a new version of a procedure (a skill) for the owner to confirm
spec_hash: 510446b1ec8db192
---

# propose

An agent proposes a procedure version. It stands for a `create` of a `procedure` in state `proposed`. Nothing proposed is served: `get @skill/<name>` serves a version only after the owner's `confirm`.

## What it needs

- `name`: lower-case letters, digits and hyphens, like `work-ticket`. It must be an Agent Skills name.
- `files`: a list of `{path, sha256}`, one per file, with a `SKILL.md` at the top. Upload each file first. `sha256` is the 64 hex digits, or `sha256:<hex>` or `blob:sha256:<hex>` as `upload` returns it.
- `focus_on`: optional, up to 10 item kinds or `tag:<tag>`.
- `tags`: optional.

## What comes back

A `create` of a procedure with each file's size read from the stored blob, the manifest `digest`, the next `version` for that name and `proposed_by` (the calling agent).

## When it fails

- `invalid_argument`: a bad name, no `files`, a bad `sha256`, a bad `focus_on`, a path or file set the manifest checks refuse (no top `SKILL.md`, a path with `..`, paths differing only in case, a file too large), a `kind` other than `procedure`, or an unknown property.
- `not_permitted`: the caller's agent name is empty or over 80 characters.
- `not_found`: a file was never uploaded.
- `conflict`: a proposed version of that name already has these files. Ask the owner to confirm that one.
- `illegal_state`: the name has used every version number.
- At `plan`, every file is also read: UTF-8 text, hidden characters refused, and `SKILL.md` needs front matter with `name` (the same) and a `description`. The reply names the file and line.

## Example

```json
{"op":"propose","name":"work-ticket","files":[{"path":"SKILL.md","sha256":"0000000000000000000000000000000000000000000000000000000000000000"}],"focus_on":["build"]}
```

## See also

- [upload](../mcp-tool/upload.md): store the files first
- [confirm](../plan-op/confirm.md): the owner's yes
- [skill](../registry/skill.md): how procedures are served
