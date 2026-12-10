---
id: views
kind: web-screen
summary: Views: the items of one kind as a list or a table, drawn from the registry and the index kept on this device
spec_hash: 8a34c09ab6b0316f
---

# views

Views, at `/views` (reached from **More**). Pick a kind (the choice lists the kinds that have items on this device, with a count) and see its items as a **list** or a **table**. Each row opens the item's page at `/i/<ID>`.

What the screen offers is not written in the page. It reads `GET /api/v1/registry` (signed in only, read only, never cached): the kinds that exist, each kind's label, the views it has (layout, which columns, the starting sort, which filters) and where an item's page lives. A new kind appears with a generic list and table; a new view or a new label is an edit to the registry data on the server (`crates/flynnosd/data/registry.json`) with no change to the web app. The server checks that data when it builds the registry (every named kind and column must exist, a sort or filter must be on a column that allows it, a layout must be one the page draws), and a test builds it from the real kinds, so a bad edit fails CI. The registry never lists a field a kind marks sensitive, and never describes people records.

Rows are rows of the item index kept on this device (see `web-screen/search`): id, kind, title, status, tags and last change, nothing else. So a view can only show those columns, and the screen works offline from the last copy. The footer says how many rows show out of how many there are, and when the copy was last synced.

Controls (all 44 px or bigger): the kind, the layout buttons, a text box that narrows by words in the id, title, status or tags, a filter for each filterable column the view lists (status, tags; the choices are the values present), and a sort column with an A to Z / Z to A button. In the table the column headings sort too. Long lists are windowed: only the rows on screen are in the page, so thousands of rows stay light. The choices are kept in the address (`?kind=`, `view`, `sort`, `dir`, `q`, and one parameter per filter), so a link or a reload comes back to the same view.

The last good registry is kept on this device (browser storage; it describes kinds and views only, no item data) and used when the server does not answer, with a note saying so. If there is no saved copy either, plain views (a list and a table over the index's own columns, one per kind found in the index) are used, with a note, so rows still show. A sort or filter value in the address that the view cannot offer is ignored. The list keeps its scroll place when the index refreshes in the background and returns to the top only when the kind, layout, filters or words change.

Empty states say why: there is nothing to draw (no registry and no items on this device), no items of that kind are on this device yet, or nothing matches the words and filters (with a Clear button). Sample rows are never shown (RL-16).

Not built yet: the board, calendar, gallery and timeline layouts, saved views, editing in place, and the registry's change notice over the event stream (the page asks again each time it opens).

Why: tickets, assets, places and notes are all shown by one generic layer that is changed by editing data, not code (F-056.5, RL-30).
