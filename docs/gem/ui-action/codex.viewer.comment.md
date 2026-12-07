---
id: codex.viewer.comment
kind: ui-action
summary: Editor: after a refused save, post the text as a comment (action codex.viewer.comment)
group: change
spec_hash: dccc6db02e69ae8d
---

# codex.viewer.comment

After a save was refused because the file changed first (someone else saved a newer version), posts your edited text as a comment on the ticket, so nothing you wrote is lost. Only offered then; elsewhere `c` says it belongs to the editor.

Example: `ctrl-s` says "not saved: the file changed since you opened it"; `c` puts your text in a comment on FT-12.

Why: a save never overwrites a version you did not see, and your work still lands somewhere you can find it.
