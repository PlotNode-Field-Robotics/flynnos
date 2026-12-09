---
id: propose
kind: plan-op
summary: plan/apply op `propose` (records plugin)
spec_hash: 510446b1ec8db192
---

# propose

An agent proposes a new version of a procedure (a skill). The op stands for one `create` of a `procedure` record in state `proposed`; it fills in each file's size from the recorded blob, the manifest digest, the next `version` for that name, and `proposed_by` (the writing agent).

Steps:

1. `upload` the `SKILL.md` and any reference files.
2. `plan {"ops":[{"op":"propose","name":"work-ticket","files":[{"path":"SKILL.md","sha256":"<hex>"},{"path":"references/review.md","sha256":"<hex>"}],"focus_on":["build","tag:review"]}]}`, then `apply`.

`sha256` takes the 64 hex digits, `sha256:<hex>` or `blob:sha256:<hex>` as `upload` returns it. `focus_on` and `tags` are optional.

Refused: a name that is not an Agent Skills name, no `SKILL.md` at the top, a path with `..` or odd characters, a file that was never uploaded (`not_found`), the same files as an existing version of that name (`conflict`), and, at `plan`, a `SKILL.md` whose front matter is not valid (it needs `name`, the same as the procedure's, and a `description` of 1 to 1024 characters). A connector cannot propose.

Nothing proposed is served: `get @skill/<name>` serves a version only after the owner's `confirm`.

Why: agents write procedures and lessons grow into them, but only Flynn makes one live (F-061.1).
