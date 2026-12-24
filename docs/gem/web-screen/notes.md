---
id: notes
kind: web-screen
summary: Your notes and the notes agents wrote for you, with tick boxes, photos, tags and what each is about
spec_hash: 67c1ddc3e485d7ef
---

# notes

Address: `/notes`

One note opens at `/notes?id=NT-12`. Notes is where your loose thinking lives: shop ideas, buy lists, "remember this". On a computer the list is at the left and the open note at the right. On a phone you see the list, and a note opens full screen with All notes to go back.

## What you can do

- **Browse.** Pinned notes come first, then the most recently changed. Each row shows the title (or the first line when there is none), a short preview, who wrote it, when it changed, how many boxes are ticked, how many photos it has, and what it is about.
- **See who wrote it.** A green chip says Flynn. A purple chip says "Agent:" and the agent's name, and "for you" when the agent wrote it for you. An agent's note is never shown as yours.
- **Filter.** All, Mine (you wrote it), Agents (an agent wrote it) and For me (an agent wrote it for you). Archived shows only the notes you archived. The tag chips under them keep only notes with that tag. Search looks for every word you type in the title, the text and the tags.
- **Write one.** New note opens a box. The first line is the title. A line that starts with `- [ ]` is a tick box. Add tags with commas between, then Save.
- **Open one.** You see the title, who wrote it, its number, when it changed, how many versions it has and its tags. If an agent wrote it, a dashed line says these are not your words.
- **Tick a box.** Press a tick box to tick or untick it. Only that box changes.
- **Make a ticket from a line.** Make ticket beside a tick box opens a box with the line as the ticket's subject; change it if you like, then Create ticket. The ticket remembers the note it came from, and the line shows "→ FT-n" from then on, a link to the ticket. Your note's text is not changed at all. Tickets made from lines that are no longer in the note are listed under it.
- **Edit.** Edit opens the text and the tags. Save keeps them; Cancel leaves the note as it was. If the note changed somewhere else in the meantime, nothing is saved: your text stays in the box and the note as it is now is shown under it. Keep mine lets the next Save write yours over it; Keep theirs puts the other text in the box.
- **Leaving with something unsaved.** Opening another note, following a menu entry, starting a new note, pressing the help, Search or Notifications button, a command, Back or Forward (also a swipe) or closing the tab asks first. Text typed while a save is still on its way stays in the box, not yet saved. The list and the open note are read again when something changes and when you come back to the tab; this never replaces what you are typing, and your search and filter stay. If your session ends while something is unsaved, it is kept in this tab only and put back in the editor when you sign in again.
- **Link it.** The About strip lists what the note is about. Link to… finds a ticket, Codex page, asset or device on this device and links it. The × beside a link takes it away.
- **Add a photo.** Add photo takes a picture or a file. Photos show in the note.
- **Pin or archive.** Pin keeps a note at the top. Archive hides it from the list; nothing is deleted.
- **Read agent notes about it.** When an agent wrote a note about this one, it is listed in a dashed box under the text. Your text above it is never changed by an agent.

## Example

On your phone you write "Shed list" with three tick boxes and add a photo of the wall. Later on the Mac you open Notes, see it pinned at the top, tick "buy hooks" and link it to the bench ticket.

## When something goes wrong

- **Offline or no answer:** the list says "The notes could not be loaded. Check the connection and try again." A note that cannot be loaded says so too. If only a later re-read of the list fails, the list stays as it was.
- **A save is refused or gets no answer:** the note says why in plain words, and that nothing was saved. The editor stays open with your text, and the words stay until a save works.
- **No notes yet, or no match:** the list says so. It never shows sample notes.

## See also

- [Capture](../web-screen/capture.md): keep a thought as an idea
- [Item](../web-screen/item.md): open what a note is about
- [note](../item-kind/note.md): the record kind
