---
id: propose
kind: plan-op
summary: plan/apply op `propose` (records plugin)
spec_hash: 510446b1ec8db192
---

# propose

An agent proposes a new version of a procedure (a skill). The op stands for one `create` of a `procedure` record in state `proposed`; it fills in each file's size from the recorded blob, the manifest digest, the next `version` for that name, and `proposed_by` (the writing agent; a name over 80 characters is refused).

Steps:

1. `upload` the `SKILL.md` and any reference files.
2. `plan {"ops":[{"op":"propose","name":"work-ticket","files":[{"path":"SKILL.md","sha256":"<hex>"},{"path":"references/review.md","sha256":"<hex>"}],"focus_on":["build","tag:review"]}]}`, then `apply`.

`sha256` takes the 64 hex digits, `sha256:<hex>` or `blob:sha256:<hex>` as `upload` returns it. `focus_on` and `tags` are optional.

Refused: a name that is not an Agent Skills name, no `SKILL.md` at the top, a path with `..` or odd characters, a file that was never uploaded (`not_found`), two paths that differ only in case, a file that is also a folder, a `SKILL.md` below the top or over 256 KiB, the same files as a version of that name still waiting for confirm (`conflict`), and, at `plan`, a `SKILL.md` whose front matter is not valid (it needs `name`, the same as the procedure's, and a `description` of 1 to 1024 characters; the front matter is read up to 200 lines or 64 KiB). Every other file is read at `plan` too: each is UTF-8 text of at most 1 MiB, whatever its name (no binary files), and one with a hidden character (zero-width, bidi, tag, private-use, control, or a lone carriage return) is refused, named as `<U+XXXX>` with its line. A front-matter key is plain (`allowed-tools`, never `"allowed-tools"`). The same checks run at `plan` on every write that sets a procedure's files or name: a `create`, an `update`, and the template of a `for_each`. A connector cannot propose.

Nothing proposed is served: `get @skill/<name>` serves a version only after the owner's `confirm`.

Why: agents write procedures and lessons grow into them, but only Flynn makes one live (F-061.1).
