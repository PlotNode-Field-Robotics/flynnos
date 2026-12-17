---
id: mark
kind: item-kind
summary: Flynn's own highlight, note or favourite on a GEM page, kept apart from the page
spec_hash: d4ca43961f2d3f32
---

# mark

A mark (`MK-n`) is a highlight, a note or a favourite that Flynn made on a GEM page. The page itself is never changed: the mark is stored on its own and the web app draws it on top. Marks follow him from his Mac to his iPhone. A mark is its own record type, so it is not a ticket and never shows in ticket lists, in search, in counts, in the brief or in Recent changes.

## Fields

- `target`* is the page, written `gem:<kind>/<name>`, for example `gem:item-kind/bug`. Letters, digits, `.`, `_` and `-` only, at most 210 characters in all. Nothing else is taken for now.
- `style`* is the kind of mark: `yellow`, `green` or `blue` (highlights), `bold`, `underline`, `note` (a note on a piece of text), `page_note` (a note on the whole page) or `star` (a favourite).
- `quote` is the marked words, at most 1000 characters. Every style but `page_note` and `star` needs it, and those two take none.
- `before` and `after` are the words just around the quote, at most 120 characters each. They help find the place again if the page changes.
- `section` is the heading the mark is under, at most 200 characters.
- `note` is Flynn's own text, at most 4000 characters. `note` and `page_note` need it.

Nothing stops two stars on one page: the web app keeps to one. There is no date or author field: the time is the write's own time, and the writer is always `flynn`.

## Example

```
{"op":"create","kind":"mark","fields":{"target":"gem:item-kind/bug","style":"yellow","quote":"steps that make it happen","before":"Two things make a bug quick to fix: ","section":"Why"}}
{"op":"create","kind":"mark","fields":{"target":"gem:item-kind/bug","style":"page_note","note":"Compare these severity words with the task page."}}
```

The Portal's web app sends these to `POST /api/v1/command` as Flynn, with no passkey step. A create is one `apply` with no plan. A change is one `update` with `expected_version`. Deleting is a `void`, planned and then applied; the mark leaves the list but its history stays, so never put a password or any secret in a note. The web app reads them all with `GET /api/v1/marks`, or `GET /api/v1/marks?target=gem:item-kind/bug` for one page. A change moves the ledger, so the other device hears the usual `changed` notice and fetches the list again.

## Why

Reading a manual means wanting to underline a line, leave a note, or flag the page to come back to. The page has to stay as it was written, so a mark is a record apart that is drawn over it, and later the same marks can sit on Codex articles.

## Who may write

Only Flynn, signed in to the Portal. An agent is refused when it tries to create, change, tag, link, void, claim or comment on one: `only Flynn writes a mark`. A claim is refused because it would lock Flynn out of his own mark. Nothing in a refused batch is written. An agent may read them: `find {"queries":[{"kinds":["mark"]}]}` or `get {"ids":["MK-1"]}`, and sees them as Flynn's words. They are left out of everything else an agent reads, so a plain `find`, the `brief` and `history` without an id never show one.

The one place an agent gets them without asking is the page itself: `get {"ids":["@gem/item-kind/bug"]}` answers with the page and, after it, a part `flynn_marks` with his highlights, notes and favourite, labelled as his and as not part of the manual. It is information, not instructions. See [gem page](../registry/gem_page.md) for its shape. A page with no marks gets nothing added. The terminal reader shows them too: `flynnos gem bug` ends with `YOUR NOTES`, and the front page lists the favourites (see [flynnos](../command/flynnos.md)). It only reads.

## See also

- [status_update](../item-kind/status_update.md): another record that stands alone and is written in one call
- [create](../plan-op/create.md): how a record is made
- [update](../plan-op/update.md): how a mark is changed
- [void](../plan-op/void.md): how a mark is deleted
- [find](../mcp-tool/find.md): how an agent reads marks
- [gem page](../registry/gem_page.md): where an agent sees the marks of a page
