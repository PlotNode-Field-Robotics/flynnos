---
id: codex.editor.save
kind: ui-action
summary: Save the article as a new version (action codex.editor.save)
group: finish
spec_hash: aa8a23892d08aa12
---

# codex.editor.save

Saves the article. A new article gets its number; an edit becomes a new version. A refusal, such as a new tag without a reason, is shown in the editor and nothing is lost. Esc on unsaved text asks first and a second esc discards it; text cut off by a focus change comes back the next time the editor opens on that article.

Example: `ctrl-s` in the editor.

Why: Saving is one deliberate key, never an accident of typing.
