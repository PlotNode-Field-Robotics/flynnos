---
id: item
kind: web-screen
summary: Item page: one item at a permanent address, with who made it, its connections and its history
spec_hash: 9fdf4dff72bbc321
---

# item

One item at a permanent address, `/i/FT-21` (the id as it is shown everywhere). The link is the same on every device, so a Find card, a Home line, a sticker or a message can all point at it. Read only apart from one box: Hand to Claude (below).

It shows:

- **Header:** the id, the kind, whether it is closed, and a quiet "Made by" mark (below), with when it was created and last changed, and its version.
- **Details:** the item's fields as plain text, in the order its kind lists them. Text that looks like markup is shown as the characters it is; nothing from an item is ever drawn as HTML. A field nobody set is not shown.
- **Connected:** the item it belongs to, the items it contains, and its live links in both directions, each a link to that item's page. An end outside the system (a web address, a GitHub issue) is shown as text and marked outside.
- **History:** the newest changes first, each with what kind of change, which fields, who, the source mark and when, and the reasons the writer gave (only when the reason is tied to this item and the change touched plain fields only; reasons from older multi-item writes, or about a sensitive or unknown field, are not sent).

An id that is not there, a voided item, an address that is not an id, and every people record all give the same plain "Not found". Signed out, the address goes to sign-in and comes back here after.

## Hand to Claude (the drop box)

A ticket that is open and is not an idea has a "Hand to Claude" button. It opens a plain note box (on a phone, dictate with the keyboard's mic) and a Send button. The note is filed as an idea under the item, tagged `handoff`, and the next agent `brief` lists it as `handed`, waiting for the agent. Nothing on the item itself is changed, so an item an agent has claimed can still be handed over. It is written by you as Flynn, with the same rights as Capture and no more. Sending again after a dropped connection is safe: the same note is filed once. Only a signed-in Portal person (or the owner) can add the `handoff` tag; TRON refuses it from any agent, by any op. An agent clears a hand-off by taking the `handoff` tag off (or closing the idea). Ideas, closed items and records that are not tickets have no button.

## Who made it (F-065.2)

Each change, and the item as a whole (by whoever created it), carries one short mark in dim text with a dotted underline, not a banner:

- **Flynn:** written by the owner or by a person signed in to the Portal.
- **Agent:** written by an agent, whatever its name. The name is shown next to the mark. Treat it as a guess until Flynn confirms it.
- **Outside:** came from a connector or another outside source.

The mark is read from the role the kernel recorded when the write was made, never from anything the writer said about itself. A write with no recorded role reads as an agent's. Confirming an agent's guess, and the swipe stack, come later and need a write route; they are not on this page yet.

## Privacy

The server sends only fields the kind's schema names and does not mark sensitive. A field marked sensitive, or one that holds a sensitive part, is never sent: not its value, not its name, not its name in the history. A kind the schema does not know gets no fields. People records follow the strictest privacy class: the page refuses them as not found (the same answer as an id that does not exist, so it never says one exists) and leaves them out of every other item's parent, children and links. That is the line Find draws too, so the page never shows more than Find could.

## The routes behind it

Needs a signed-in session (an agent token is refused), like every route but health and build. The answer is never cached.

- `GET /api/v1/items/{id}`: the id must look like `FT-21` (one to three capital letters, a dash, digits), else 400 `bad_id`; no query is taken (400 `bad_query`). Unknown, voided or hidden: 404 `not_found`.
- Answer: `id`, `kind`, `v` (the version token), `title`, `created`, `updated` (milliseconds, UTC), `closed` (or null), `provenance` (`by`, `prov`), `fields` (`name`, `type`, `value`), `parent`, `children` and `links` (id, kind, title of the other end; `dir` and `ty` for links), and `history` (up to 50 entries: `seq`, `t`, `by`, `prov`, `what`, `fields`, `why`).
- No comments are sent yet.
- `POST /api/v1/handoff`: `{about, note, idempotency_key}` and nothing else (400 `bad_capture` otherwise). Runs one `capture` op as you (an idea, parent `about`, tag `handoff`, subject the note's first line, body the whole note). The id must look like `FT-21`; the note is 1 to 3000 bytes (a wide script gets fewer characters). An item that cannot take a child is refused 422.

Why: a permanent address is what stickers, the extension and Claude's links point at, and the page must never be a way around what Find and the sensitive-field rules keep out. A page shows only what the server sent, never sample data (RL-16).
