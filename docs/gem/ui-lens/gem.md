---
id: gem
kind: ui-lens
summary: UI lens `gem`
spec_hash: 43673653b45a3b68
---

# gem

The GEM viewer lens: reads GEM pages (Guide, Examples, Manual) in PORTAL, keyboard first.

- **Opens** with `K` (on the page for the focused panel) or `:` `gem`.
- **Reads** the pages from ARCADE over the existing MCP link with `get @gem` (the list) and `get @gem/<kind>/<slug>` (a page), on a link of its own, in the background, once. After that it needs no link.
- **Moves** with vim keys: `j`/`k`, `ctrl-d`/`ctrl-u`, `ctrl-f`/`ctrl-b`, `g g`/`G`; `J`/`K` for the next and previous page.
- **Searches** every page offline with `/`.
- **Links:** `f` labels every link on screen, type the label to follow it; `backspace` goes back. A link is `[text](gem://kind/slug)`, or a `code` word that is exactly one page's id.
- **Favourites:** `*` stars a page, `F` shows only the stars. Kept on the Mac.

Why: the pages are only useful if reading them costs less than guessing.

See also [the screen and its keys](gem://ui-screen/gem.viewer), [how the pages are listed](gem://registry/gem) and [how one page is read](gem://registry/gem_page).
