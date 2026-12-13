---
id: help
kind: web-screen
summary: Read the FlynnOS manual, with a front page, a list that folds by section and the page beside it
spec_hash: 930025e5a5d8ca27
---

# help

Address: `/help`

GEM is the manual for FlynnOS, read here in the Portal. Open it when you want to know what a screen, a record, a command or a setting does.

## What you can do

- **Press the ?** at the top of any screen. It opens the page about that screen. If you typed something that is not saved, it asks first.
- **Start at the front page.** Choose GEM in the menu. It has a big search box, a card for each section and the pages you opened last on this device. Press a card to open that section in the list. On a phone the list is the front page, with the last three pages above it.
- **Open a section.** The list has four: Portal screens, Records, Terminal and For agents. Each shows its number of pages. Press the arrow to open or close it. Big sections hold smaller groups that fold the same way.
- **See where you are.** Opening a page opens its section. That section is lit, and its name stays at the top while the list scrolls.
- **Collapse all** closes everything except the section you are in. This device remembers what you leave open.
- **Find a page.** Type in the box above the list. It looks at names, summaries and all the text inside the pages.
  - Every word you type has to be in the page. A few words also find another word for the same thing: `passkey` finds Face ID.
  - Under a match you see the line it was found in. Press it and the page opens at that line, marked.
  - Sections with a match open by themselves, the best match first. Clear the box and the list is as it was.
- **Jump inside a page** with On this page. The part you are reading is lit. On a computer it is on the right, and the button beside the title hides it. In a narrow window or on a phone it folds out above the text.
- **Change the list's width.** Drag the line beside it, or use the arrow keys on it. Double-click puts it back.

On a phone you get the list first, then the page. All pages, at the top, goes back.

A page marked Not written yet has a name but no text.

## Example

Open Records, then Bug, then press `waiting` under On this page. The address `/help?p=status/bug.waiting` goes to the same spot, so you can keep or share it.

## When something goes wrong

- **Offline:** the pages come from the server and are not kept on this device. The screen says they are not available and shows Try again.
- **Only names were searched:** the server could not look inside the pages just now. Names and summaries still work.
- **No such page:** the address names a page this server does not have. Pick one from the list.

## See also

- [All screens](../web-screen/more.md)
- [Search](../web-screen/search.md), for your own records
