---
id: tickets.view.save
kind: ui-action
summary: Save the filter as a view (action tickets.view.save)
group: filter
spec_hash: 1e72b83d28fcf9aa
---

# tickets.view.save

Saves the current filter, sort and grouping under a name. Views are kept on this Mac in `saved-views.json` beside `flynnos.toml` (the service has no saved-view ops yet, GH #54), so they work with the link up or down; saving a name again replaces that view. They appear under `V`.

Example: Press `Z`, type `my bugs`, press enter. An empty name is refused in the box, without asking the service.

Why: Reuse a filter in one key.
