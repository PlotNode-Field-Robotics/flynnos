---
id: help
kind: web-screen
summary: Help: the GEM help pages in a list grouped by kind with a filter, and one page read as Markdown, read only
spec_hash: 7a01a618e030cc90
---

# help

The help pages (GEM) in the Portal, at `/help` (All screens, then Help). Read only: nothing here writes anything.

- **The list:** every page built into this server, grouped by kind (command line, MCP tool, web screen, config key and so on), each with its name and a one-line summary. The filter box keeps the pages whose kind, name or summary has every word you type; a line under it says how many of the pages show.
- **One page:** pick a page and it opens in place at `/help?p=<kind>/<name>`, so back, reload and a shared link all work. A link at the top returns to the list. The text is drawn by the same safe Markdown reader as a Codex article: markup in the text stays plain characters, and a link is kept only when it points to http, https or one of our own item pages.
- **Where the pages come from:** the server sends the pages it was built with, the same ones Claude reads with `get @gem`. The Portal never reads a file by a name you give it: a page name is only looked up in that built-in list, and a name that is not in it is "No such page".
- **When it is not there:** if the server cannot be reached the screen says the pages are not available and offers Try again. Nothing is guessed or filled in (RL-16).

Example: open All screens, Help, type `github` in the filter, and open the `github` web-screen page to read what the GitHub screen shows.

Why: the answer to "what does this do?" should be one tap from where you are, written for exactly the code that is running, without opening GitHub or asking Claude. Every control is at least 44px and has a visible label (touch first).

The route behind it is `GET /api/v1/gem` (the list) and `GET /api/v1/gem/<kind>/<name>` (one page). Both need a signed-in session, answer 404 for any name that is not a page, and take no parameters.
