---
id: help
kind: web-screen
summary: Read the FlynnOS manual, with a front page, a list that folds by section and the page beside it. Highlight, underline, add notes to and star its pages
spec_hash: 930025e5a5d8ca27
---

# help

Address: `/help`

GEM is the manual for FlynnOS, read here in the Portal. Open it when you want to know what a screen, a record, a command or a setting does.

## What you can do

- **Press the ?** at the top of any screen. It opens the page about that screen. If you typed something that is not saved, it asks first.
- **Go to the screen.** A page about a screen has an Open link under its summary.
- **Start at the front page.** Choose GEM in the menu. It has a big search box, your starred pages, a card for each section and the pages you opened last on this device. Press a card to open that section in the list. On a phone the list is the front page, with the last three pages above it.
- **Open a section.** The list has four: Portal screens, Records, Terminal and For agents. Each shows its number of pages. Press the arrow to open or close it. Big sections hold smaller groups that fold the same way.
- **See where you are.** Opening a page opens its section. That section is lit, and its name stays at the top while the list scrolls.
- **Collapse all** closes everything except the section you are in. This device remembers what you leave open.
- **Find a page.** Type in the box above the list. It looks at names, summaries and all the text inside the pages. Press Enter to open the best answer.
  - Every word you type has to be in the page. A few words also find another word for the same thing: `passkey` finds Face ID.
  - Under a match you see the line it was found in. Press it and the page opens at that line, marked.
  - Sections with a match open by themselves, the best match first. Clear the box and the list is as it was.
- **Jump inside a page** with On this page. The part you are reading is lit. On a computer it is on the right, and the button beside the title hides it. In a narrow window or on a phone it folds out above the text.
- **Change the list's width.** Drag the line beside it, or use the arrow keys on it. Double-click puts it back.

On a phone you get the list first, then the page. All pages, at the top, goes back.

**Marks: highlight, underline, add notes and star**

These are yours. They are kept on the server, so they follow you from your Mac to your iPhone, and they never change the manual itself.

- **Mark words.** Select words in a page. A bar shows: yellow, green, blue, bold, underline and a note. Press one and the words are marked. On a computer the bar floats above the words. On a phone it sits along the bottom. A mark may cross code, bold text, a link, a table cell or several paragraphs.
- **Change or remove a mark.** Press a mark, or select exactly its words. The bar then also has a bin. Press a colour to change it, the note button to write or edit its note, and the bin to remove it. After Remove you see Removed. Undo for a few seconds.
- **Add a note.** Press the note button in the bar. A small number appears after the words. It is not part of the text, so copying and printing leave it out.
- **Your notes.** Press the note button next to the title. On a wide window the notes are on the right, under On this page. Otherwise they slide up from the bottom. First comes one note for the whole page, then your marks in the order of the page. Press one and the page scrolls to it and flashes it. The line at the top says Saved, Saving, Waiting for the connection, or Not saved with Try again.
- **Star a page.** The star next to the title makes it a favourite. Favourites show on the front page above Sections, and the part disappears when you have none. Press the star again to take it away.
- **With the keyboard.** After you select words, press Alt and M to go to the bar. Use the left and right arrow keys, Enter to press, and Escape to close it.

**When the words are gone.** A mark is found again by its words and the words around them. If the page changed and the words are still there once, the mark stays with them. If they are gone, or they appear in several places and no place is clearly the right one, the mark goes to Needs a look at the end of your notes. It shows the old words. Place again lets you select new words and confirm. Delete removes it. A mark is never put on a guess.

**Deleted notes stay in the history.** A removed mark leaves your list, but the server keeps its history. Never put a password or any secret in a note.

A page marked Not written yet has a name but no text.

## Example

Open Records, then Bug, then press `waiting` under On this page. The address `/help?p=status/bug.waiting` goes to the same spot, so you can keep or share it.

## When something goes wrong

- **Offline:** the pages come from the server and are not kept on this device. The screen says they are not available and shows Try again. Your marks are different: a change you make with no connection waits on this device and goes to the server, once, when the connection is back. The line over your notes says Waiting for the connection. Marks you read before stay readable. Signing out on purpose clears them and every change still waiting on this device. The warning first says how many captures, mark changes and notes that is, so you can cancel. Words you are still typing are kept for the next start if the page closes.
- **A server that is restarting or down** sets nothing aside: your changes wait and go out by themselves when it is back.
- **The server keeps failing on one change** while it works for everything else: after three tries it is set aside, and it gets one more try later. The line over your notes says Not saved, and the change shows Try again and Discard. The other changes are sent as usual.
- **A note changed on two devices:** nothing you typed is lost. Both texts are shown under the note and you choose Keep mine or Keep theirs.
- **The server has no marks yet:** the star, the note button and the bar are not shown, and the pages read as before.
- **Only names were searched:** the server could not look inside the pages just now. Names and summaries still work.
- **No such page:** the address names a page this server does not have. Pick one from the list.

## See also

- [All screens](../web-screen/more.md)
- [Search](../web-screen/search.md), for your own records
