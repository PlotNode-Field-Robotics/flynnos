---
id: ui.tickets.full
kind: ui-action
summary: Tickets full screen (action ui.tickets.full)
group: open
spec_hash: b8003af8742ab89d
---

# ui.tickets.full

`t` opens the Tickets view full screen, the way `m` does for Claude · Live; `esc` returns to the main view.

- `t` from anywhere: the list, lanes, a ticket and every pop-up (edit, comment, capture, filter, move) get the whole body, so subjects and lane names are not cut short.
- `t` again, or `esc` with no pop-up open: back to the four panels.
- `space t` still just moves focus to the small Tickets panel (see `ui.focus.tickets`).

Why: the panel in the corner is for a glance; working on tickets needs room.
