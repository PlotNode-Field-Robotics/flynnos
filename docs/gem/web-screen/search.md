---
id: search
kind: web-screen
summary: Find anything by its words or id, in titles, bodies and comments, and capture a thought if nothing matches
spec_hash: 7429a35b7a9099fc
---

# search

Address: `/search`

Search finds a ticket or record from a few words or its id. It answers as you type: first ids, titles and tags from a list kept on this device, which is fast and works with no connection, then what the server finds inside bodies and comments. The same box opens over any screen with Cmd K (Ctrl K elsewhere).

## What you can do

- **Open it.** Press the magnifying glass at the top right of any screen, or use the shortcut `g s`. It opens at `/search`, with the cursor in the box.
- **Keep the address.** On the Search screen the address holds your words (`/search?q=pump`): a link or a reload runs the search again, and Back leaves the screen rather than undoing letters. A reload or an opened link sends that address to your server, as any page does.
- **Search.** Type words or an id. Every word you type must match somewhere in the id, title, tags, kind or status. An id matches from its start: `ft-2` finds FT-2 and FT-21. A title matches words that begin with what you typed, or any text inside it. Kind and status match whole words, such as `bug` or `waiting`. The best match is first; Enter opens it.
- **Read what is inside.** Under the title matches, results are grouped: Tickets, Codex, Decisions and rules, Notes, Status updates, Assets, Devices, Projects, Other and Help pages. Assets, projects and other records are found by their names and plain fields, and attached files by their name and caption. An asset nobody has confirmed says so. The serial number, plate, VIN and location fields are never searched, nor any field marked sensitive; the same text typed into a body, note, comment or file name is ordinary text and is found. People records and marks are never searched, their ids read [hidden] and cannot be searched for, and a file that is also attached to one of them is left out. An ignored asset is left out. The first 8 words are looked for. Each shows the section or comment it was found in, with the found words marked, and a table row read as its column names and cells; pressing it opens the item at that place. Up to 8 per group; the number beside the name is how many there are. A typo or the start of a word also finds it.
- **Filter it.** Once you type, buttons under the box keep one kind of result, or only open or closed items. On the Search screen a filter stays after a reload. The `/` key opens Search from any screen.
- **Narrow it.** Start with `t:` to look at tickets only, or `n:` for notes only. `t:pump` finds tickets about pumps.
- **Read the best match.** It is shown as a card with the id, kind, status, last change date, version and tags. Press its id, or Enter in the box, to open the item page. The other matches are rows below it, up to 12 in all. Press a row to open it.
- **Capture.** If you typed words without a prefix, a Capture this card shows them. Capture it saves them as a new idea, one line of at most 80 characters. If you press it again for the same words, it says "Already captured". It needs a connection: when it cannot send, it says it may not have been sent. Trying again is safe and cannot file the thought twice.

The line at the bottom says how many items the copy holds and when it was last updated. People records are never in it.

## Example

You type `pump ft-1`. Only tickets with a word starting `pump` and an id starting `ft-1` show. You press the best match, and the item page opens. If nothing matches, here or on the server, the screen says "Nothing found." above Capture this.

## When something goes wrong

- **Offline:** in an app that is already open, search still answers from the last copy, and the bottom line says "Offline. Searching the copy from" the date. If there is no copy yet, it says so, and nothing can be found until you are online once.
- **Started or reloaded with no signal:** the app shows the sign-in page, and Search cannot be opened until the server answers and you press Try again.
- **The copy is old:** the bottom line says when it was synced. Changes made elsewhere show up after it syncs again.
- **A ticket is missing:** it may be new and not synced yet, or it is a person's record, which is never kept here.

## See also

- [Item](../web-screen/item.md): the page a match opens
- [Home](../web-screen/home.md): what changed
- [idea](../item-kind/idea.md): what Capture it creates
- [capture](../plan-op/capture.md): the change behind it
