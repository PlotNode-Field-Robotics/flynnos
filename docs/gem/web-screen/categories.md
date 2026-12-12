---
id: categories
kind: web-screen
summary: Areas and sub-categories for tickets: add, rename, hide
spec_hash: e0fa725d3e56c442
---

# categories

Where tickets are filed, at `/categories` (Tickets, then More, then Categories; or **All categories** in the New ticket form). Back goes up to Tickets.

- **The list:** one card per area with its sub-categories under it, by name, each with its open tickets. An area's number includes what is under it, hidden ones too. A line at the end says how many open tickets are in no category.
- **Add area, Add sub-category:** type a name. The code is made from it and shown ("Research & Development" is `research-development`; accents are dropped, anything that is not a letter or digit becomes a dash, 40 characters at most). A code already used says so, and says when the one that has it is hidden.
- **Rename:** changes the name people read. The code stays, so no ticket changes.
- **Hide:** no new ticket can be filed there. Tickets already in it keep it and its name. Hiding an area asks first, because its sub-categories hide with it.
- **Hidden (n):** folded at the end, each with **Show again**. Showing an area brings back the area alone; show its sub-categories after it, one by one.

**What needs Face ID.** Adding, hiding and showing an area is Flynn's alone (CLU `TK-010`, `TK-014`), so each asks for a fresh passkey check for exactly that change (`POST /api/v1/owner/begin`, then `/finish`). Sub-categories and every rename are ordinary signed-in changes through `POST /api/v1/command`.

**Where it comes from.** `GET /api/v1/categories`, a read for a signed-in person only: `{unsorted_open, categories: [{id, v, code, label, hidden, open}]}`. `hidden` is true for an archived category and for one under an archived area; `open` counts the open tickets filed under that very code. The New ticket form and the Area filter use the same answer. If it cannot be read the page says so and shows no made-up list.

Example: a new project needs its own shelf. Press **Add area**, type "Boat shed", check the code `boat-shed`, and press **Add with Face ID**.

Why: the shelves should be tidy and Flynn's to change, without a terminal (FT-685).
