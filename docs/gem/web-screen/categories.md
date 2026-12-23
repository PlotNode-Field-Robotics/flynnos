---
id: categories
kind: web-screen
summary: The shelves tickets are filed on: areas and the sub-categories under them, where you add, rename, hide and bring them back
spec_hash: e0fa725d3e56c442
---

# categories

Address: `/categories`

Categories shows the areas that tickets are filed under, and the sub-categories inside each area, with how many open tickets each holds. Use it to keep the shelves tidy without a terminal. Open it from Tickets, then the More menu, then Categories, or press All categories in the New ticket form. Back goes up to Tickets.

## What you can do

- **Read the list.** Each area is a card with its sub-categories under it, by name. A number such as "3 open" counts open tickets. An area's number includes the ones under it, hidden ones too. A line at the end says how many open tickets are in no category.
- **Open the tickets behind a count.** Press a count above zero. Tickets opens showing those tickets: an area's count shows its sub-categories' tickets too, and the line at the end shows the ones in no category. A FlynnOS area shows even when Hide FlynnOS is on.
- **Add an area.** Press Add area, type a name, and press Add with passkey. The code is made from the name and shown, for example "Research & Development" gives `research-development`. Accents are dropped, anything that is not a letter or digit becomes a dash, and 40 characters is the most. A code already in use says so, and says when the one that has it is hidden.
- **Add a sub-category.** Press Add sub-category under an area, name it, and press Add.
- **Rename.** Rename changes the name people read. The code stays, so no ticket changes.
- **Hide.** Hide stops new tickets being filed there. Tickets already in it keep it. Hiding an area first asks and names the sub-categories that hide with it, then asks for your passkey with Hide with passkey. If the list changed while you were reading, nothing is hidden and you are asked again with the new list.
- **Bring back.** Hidden (n) is folded at the end. Show again brings one back, and Show again with passkey does it for an area. Showing an area brings back only the area, so show its sub-categories after it.

Adding, hiding and showing an area need a fresh passkey check for exactly that change. Sub-categories and every rename are ordinary changes.

## Example

A new project needs its own shelf. You press Add area, type "Boat shed", see the code `boat-shed`, and press Add with passkey. After Face ID, "Area “Boat shed” added." shows, and you can add a sub-category "Hull" under it.

## When something goes wrong

- **Offline or no answer:** the page says "Cannot load the categories. Nothing is shown because nothing has been read." with Try again. With an old list it says the list may be out of date. Changes need the server and do nothing offline.
- **No clear answer after a change:** the page says it is not known if it was done, and reads the list again before you try twice. Only a real refusal says nothing was changed.
- **Someone changed it first:** "This category changed since the page was read. Nothing was changed."

## See also

- [Tickets](../web-screen/views.md): the ticket list and the New ticket form
- [category](../item-kind/category.md): the record behind each shelf
- [add_category](../plan-op/add_category.md): the change Add makes
