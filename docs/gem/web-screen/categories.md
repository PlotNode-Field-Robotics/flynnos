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
- **Hide:** no new ticket can be filed there. Tickets already in it keep it and its name. Hiding an area asks first and names the sub-categories that hide with it. The list is read again before it asks, and if the server's plan would hide any others than it named, nothing is hidden: it shows the new list and asks again, before the passkey check (FT-686).
- **Hidden (n):** folded at the end, each with **Show again**. Showing an area brings back the area alone; show its sub-categories after it, one by one. A sub-category whose area has no record is listed too, but cannot be shown again here.

**What needs a passkey.** Adding, hiding and showing an area is Flynn's alone (CLU `TK-010`, `TK-014`), so each asks for a fresh passkey check for exactly that change (`POST /api/v1/owner/begin`, then `/finish`). Sub-categories and every rename are ordinary signed-in changes through `POST /api/v1/command`.

**Where it comes from.** `GET /api/v1/categories`, a read for a signed-in person only: `{unsorted_open, categories: [{id, v, code, label, hidden, open}]}`. `hidden` is true for an archived category and for one under an archived area; `open` counts the open tickets filed under that very code. The New ticket form and the Area filter use the same answer. If it cannot be read the page says so and shows no made-up list. When a change was sent and no clear answer came back, the page says it is not known if it was done and reads the list again; only a real refusal says nothing was changed (FT-686).

Example: a new project needs its own shelf. Press **Add area**, type "Boat shed", check the code `boat-shed`, and press **Add with passkey**.

Why: the shelves should be tidy and Flynn's to change, without a terminal (FT-685).
