---
id: ui.cancel
kind: ui-action
summary: Close the pop-up, or leave zoom (action ui.cancel)
group: finish
spec_hash: 614539bd3e7ee9ff
---

# ui.cancel

Closes the topmost thing: the terminal, then the keys list, then an open dialog, then zoom.

Example: Press `esc` in a dialog: it closes without saving. With nothing open, esc does nothing.

Why: One key always steps back out, in the same order things were opened.
