---
id: views
kind: web-screen
summary: Views: the items of one kind as a list or a table, drawn from the registry and the index kept on this device
spec_hash: 8a34c09ab6b0316f
---

# views

Views, at `/views` (reached from **More**). Pick a kind (the choice lists the kinds that have items on this device, with a count) and see its items as a **list**, a **table** or a **board**. Each row opens the item's page at `/i/<ID>`.

What the screen offers is not written in the page. It reads `GET /api/v1/registry` (signed in only, read only, never cached): the kinds that exist, each kind's label, the views it has (layout, which columns, the starting sort, which filters) and where an item's page lives. A new kind appears with a generic list and table; a new view or a new label is an edit to the registry data on the server (`crates/flynnosd/data/registry.json`) with no change to the web app. The server checks that data when it builds the registry (every named kind and column must exist, a sort or filter must be on a column that allows it, a layout must be one the page draws), and a test builds it from the real kinds, so a bad edit fails CI. The registry never lists a field a kind marks sensitive, and never describes people records.

Rows are rows of the item index kept on this device (see `web-screen/search`): id, kind, title, status, tags and last change, nothing else. So a view can only show those columns, and the screen works offline from the last copy. The footer says how many rows show out of how many there are, and when the copy was last synced.

Controls (all 44 px or bigger): the kind, the layout buttons, a text box that narrows by words in the id, title, status or tags, a filter for each filterable column the view lists (status, tags; the choices are the values present), and a sort column with an A to Z / Z to A button. In the table the column headings sort too. Long lists are windowed: only the rows on screen are in the page, so thousands of rows stay light. The choices are kept in the address (`?kind=`, `view`, `sort`, `dir`, `q`, and one parameter per filter), so a link or a reload comes back to the same view.

The last good registry is kept on this device (browser storage; it describes kinds and views only, no item data) and used when the server does not answer, with a note saying so. If there is no saved copy either, plain views (a list and a table over the index's own columns, one per kind found in the index) are used, with a note, so rows still show. A sort or filter value in the address that the view cannot offer is ignored. The list keeps its scroll place when the index refreshes in the background and returns to the top only when the kind, layout, filters or words change.

Empty states say why: there is nothing to draw (no registry and no items on this device), no items of that kind are on this device yet, or nothing matches the words and filters (with a Clear button). Sample rows are never shown (RL-16).

**Board.** A kind whose registry fields include a closed `status` list also gets a **Board** layout button (the page's own layout, not a registry view): one column per status value, a card per item, and a "No status" column for any item whose status is not in the list. A card moves by dragging it to another column or by its **Move to** list (44 px, reachable by keyboard and thumb). A move is sent through the command route as a plan, then an apply of that plan; the card changes column when the index refreshes, and a refused move says so and leaves the card where it was.

**Smart filters.** Buttons for named questions the server runs (`GET /api/v1/smart` lists them, `GET /api/v1/smart/{id}` runs one): Blocked on me (blocked and waiting on the owner), Due this week, Recent decisions, Shop & fleet (a category filter). They are kept as data in `crates/flynnosd/data/smart_filters.json`, each a selector in the `find` filter language, checked against the real schema by a test. A run answers with index rows (never more than the index holds, no people records, at most 500, newest first) shown as a table across kinds; the address carries `smart=<id>`. If the server lists none, none are offered; a filter it cannot run shows an empty state, never a guess.

**Saved views.** **Save this view** names the screen's current choices (kind, layout, sort, filters, words, smart filter); a saved view's button puts them back and a cross removes it. They are kept on this device only (browser storage) and the screen says so. Sharing them across devices would be a new kind of stored record and waits on a decision (RL-30).

**Bulk edit.** Each row has a 44 px checkbox (and the table header picks all shown rows). With rows picked, a bar offers a field (the closed lists the registry gives the kind) and a value, then **Preview changes**: the server's own dry run (a plan) listing each item and what changes, with nothing written. **Apply** commits that plan as one change with one receipt; **Undo** takes the receipt back. Rows that already have the value are left out; rows of different kinds cannot be edited together; at most 200 rows. A stale pick is refused by the server and nothing is written.

Not built yet: the calendar, gallery and timeline layouts, saved views shared between devices and their `/v/<view>` addresses, editing in place, and the registry's change notice over the event stream (the page asks again each time it opens).

Why: tickets, assets, places and notes are all shown by one generic layer that is changed by editing data, not code (F-056.5, RL-30).
