---
id: tickets.viewer.close
kind: ui-action
summary: Close the viewer (leave insert mode, the editor, the search) (action tickets.viewer.close)
group: open
spec_hash: f7e3a3e456327ff4
---

# tickets.viewer.close

Closes the viewer window. While editing it first leaves insert mode, then the editor; with unsaved changes it asks once more before it discards them. While typing a search it cancels the search.

Example: `esc` in the viewer goes back to the ticket. In the editor: `esc` (normal mode), `esc` (leave; a warning if there are unsaved changes), `esc` again discards them.

Why: One key always gets you out, and an edit is never lost by a single stray key.
