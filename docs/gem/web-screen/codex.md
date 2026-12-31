---
id: codex
kind: web-screen
summary: The Codex landing: search, the area tree, filters, what needs a look, and every page as a picture card
spec_hash: 9bff5dc6908073d2
---

# codex

Address: `/codex`

The Codex is where the pages about your devices, manuals, jobs and tools live. The landing shows every page as a card with its main picture, newest change first. A card opens the page.

## What you can do

- **Search.** Type in the big box. Every word must match. Filters work too: `CDX-12` opens that page's card, `area:solar`, `tag:eg4`, `type:how-to`, `claim:disputed`, and `-word` leaves a word out. `has:pdf`, `has:photos`, `has:claims`, `has:differ` and `has:unchecked` turn on the matching filter.
- **Pick an area.** On a computer the area tree on the left counts the pages in each area; a sub-area counts in its parent too. Press one to keep only those pages, and press it again (or All areas) to clear it. On a phone the areas are a row of chips you can scroll.
- **Filter.** Has photos, Has a PDF, Has claims, Sources differ and Not checked by you, then Type and Tags. Each count says how many pages the other choices leave. On a phone these fold under Filters.
- **Open an attached file.** On a page, under Files, a Markdown or text file has Open, which shows it there. An HTML or SVG file is shown as its words. PDFs have Read it here, and pictures open large.
- **See what needs a look.** The strip at the top counts the pages an agent changed since you last read them, the pages where two sources give different values for one fact, the pages with a disputed fact, and the uploaded files that wait for a page. Press one to see those pages; the last one opens the list of the files that are on nothing.
- **See the files on no page.** Press "files wait for a page" for Files not attached to anything: uploaded files that no ticket or page uses, in two groups with counts, "Never attached to anything" and then "From something that was removed", newest first (at most 200 in all). The number on the button counts the first group only; when that group is empty the button reads "files from removed things". A file in the second group says what it was on ("was on CDX-40, removed" and the day when that record was removed, or "taken off FT-12" when it is still there). Each file is shown with its name (or that it has none), type, size, when it was uploaded and by whom. They stay until you forget them. Press Open to read one in the page: pictures (PNG, JPEG, GIF, WebP, up to 25 MB), PDF (as page pictures), Markdown, and text such as CSV, JSON, YAML, a log or a script (up to 1 MB). An HTML or SVG file is shown as its words, never as a page. Every other type, sound and video included, has no Open. Download to look at it saves a copy. More, then Forget this file, works as on a ticket (see [Item](../web-screen/item.md)). A file that only an older version of a page names says "An older version of CDX-n uses this", here and on the forget sheet. A file a hidden record once used has no name and no download here; files such records still use are only counted.
- **Forget several at once.** In Files not attached to anything, Choose files puts a tick box on each file; none is ticked at the start. Each group has Tick all in this group, with its count, which unticks them when pressed again. Forget N files opens a sheet with the count, every name and the same warnings as for one file; tick I understand this cannot be undone, then one Face ID / Touch ID check, good for exactly those files and no others. At most 100 at once. A file that came into use meanwhile, was forgotten already or is unknown is left and named afterwards with why; the others are forgotten. Closing the sheet changes nothing.
- **Change a page's picture.** On the page itself, press Change picture under its picture (Add a picture when it has none): press another of its pictures, Add a new picture from the phone or computer, or Back to automatic, which shows the first one attached. A signed-in session is enough; no Face ID or Touch ID.
- **Read a card.** Each card shows the main picture (the chosen cover, else the first picture attached), the page number and area, the title, the facts' marks as coloured counts (source says grey, Flynn saw green, tested cyan, disputed amber), Sources differ when it applies, how many photos and PDFs, and the day it last changed. Not checked means an agent changed it since you read it. A page with no picture shows a plain tile with its type. A pinned page says Pinned, and says so when an agent changed it since you pinned it; pin and unpin it on the page itself.

What you picked stays while you read a page and come back.

## Example

You type `inverter` and see three cards. You press Sources differ in the strip, open the one card left, and read the two facts that disagree.

## When something goes wrong

- **Offline or no answer:** the page says "The Codex could not be loaded. Check the connection and try again."
- **Nothing matches:** the page says so; press Clear.
- **No pages yet:** the page says so. It never shows sample pages or stand-in pictures.
- **A picture does not load:** its card says "Picture did not load".

## See also

- [Item](../web-screen/item.md): a Codex page as you read it
- [article](../item-kind/article.md): the fields of a page
- [Views](../web-screen/views.md): the Tickets list
