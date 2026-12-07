---
id: ui.gem
kind: ui-action
summary: GEM page for what is focused (action ui.gem)
group: open
spec_hash: a42a931c5ace253f
---

# ui.gem

`K` opens the GEM viewer on the page for what you are looking at: with the System panel focused it shows the System panel's page, with Tickets focused the Tickets panel's page, and so on. Inside the viewer `K` instead means "previous page" (see `gem.prev`).

- `s` then `K`: read about the System panel.
- `:` then `gem`: open the viewer without picking a page (`gem.open`).
- If a page is missing the viewer opens on the list.

Why: help should be one key away from the thing that confuses you. Without the viewer installed, `K` says so in one line.
