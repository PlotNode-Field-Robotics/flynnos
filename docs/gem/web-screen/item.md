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
- **Files:** the files attached to it (only when there are some), each a link by its file name with its size and caption. A picture or a plain text file opens in a new tab; anything else (a PDF, an archive) is saved to the device under its own name. Nothing is drawn from the file's contents on this page.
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

## Codex articles (the reader)

An address like `/i/CDX-5` is a Codex article, and the same page reads it as an article instead of a list of fields (stage 8). It is still read only.

- **Reading column:** the body is Markdown text, drawn in a column about 640 px wide (the full width on a phone). Headings, paragraphs, bullet and numbered lists, quotes, code blocks, bold, italics and inline code are drawn. A link is kept only when it goes to an http or https address or to another item page; any other link (such as a `javascript:` one) keeps its words and loses the link. Markup typed into the body (a script tag, an image tag) shows as the characters it is and never runs.
- **Header facts:** the article type, area, whether it is pinned or starred, its tags, why it is stored, and what the whole article applies to (model, hardware revision, firmware).
- **Attachments:** a strip of the files. The same file name added again is a new version: the strip shows the newest, says how many versions there are, and lists the older ones under "Older versions". There is no download link yet, because the Portal has no file route; the strip shows name, size, who added it and when.
- **Claims:** each claim carries one visible label, spelled out in words and not by colour alone: **Source says** (taken from a source, not checked here), **Flynn saw** (Flynn saw it himself), **Tested** (tried on the real equipment) or **Disputed** (sources or tests disagree). A claim stored with any other mark is shown as **Unmarked**, never promoted to one of the four. Each claim also shows what it applies to, its source and when, when they are set.
- **Versions:** every change that touched plain fields, newest first, as `v3`, with the kind of change, which fields, who wrote it with the same source mark as the history, and when. The current one is marked.
- **Not shown:** import bookkeeping (where an import found it, its hash) and the text pulled out of files for search.

## Privacy

The server sends only fields the kind's schema names and does not mark sensitive. A field marked sensitive, or one that holds a sensitive part, is never sent: not its value, not its name, not its name in the history. A kind the schema does not know gets no fields. People records follow the strictest privacy class: the page refuses them as not found (the same answer as an id that does not exist, so it never says one exists) and leaves them out of every other item's parent, children and links. That is the line Find draws too, so the page never shows more than Find could.

## The routes behind it

Needs a signed-in session (an agent token is refused), like every route but health and build. The answer is never cached.

- `GET /api/v1/items/{id}`: the id must look like `FT-21` (one to three capital letters, a dash, digits), else 400 `bad_id`; no query is taken (400 `bad_query`). Unknown, voided or hidden: 404 `not_found`.
- Answer: `id`, `kind`, `v` (the version token), `title`, `created`, `updated` (milliseconds, UTC), `closed` (or null), `provenance` (`by`, `prov`), `fields` (`name`, `type`, `value`), `parent`, `children` and `links` (id, kind, title of the other end; `dir` and `ty` for links), and `history` (up to 50 entries: `seq`, `t`, `by`, `prov`, `what`, `fields`, `why`).
- `attachments` in the answer: the item's live file attachments (`link`, `hash`, `filename`, `caption`, `size`, `mime`, and `inline`, whether the browser may show the type). Attached files are not repeated under `links`.
- For an article (`kind` is `article`) the answer also has an `article` section and `fields` is empty. The section holds `type`, `area`, `why`, `body` and `notes` (Markdown source as plain text, never HTML), `tags`, `need`, `applies`, `claims` (`text`, `mark` or null, `applies`, `source`, `at`), `pinned`, `favorite`, `label`, `files` (`name`, `blob`, `size`, `mime`, `at`, `by`, `caption`, `versions`, `older`), `current` and `versions` (`v`, `t`, `by`, `prov`, `what`, `fields`). It follows the same rules as `fields`: a sensitive field is never in it, a person record's id (such as `PE-7`) written anywhere in an article's answer (body, claims, file names, reasons, titles of connected items) is replaced by `[hidden]`, its files are not repeated in `links`, and a change that touched only sensitive or unknown fields is not listed as a version.
- No comments are sent yet.
- `POST /api/v1/handoff`: `{about, note, idempotency_key}` and nothing else (400 `bad_capture` otherwise). Runs one `capture` op as you (an idea, parent `about`, tag `handoff`, subject the note's first line, body the whole note). The id must look like `FT-21`; the note is 1 to 3000 bytes (a wide script gets fewer characters). An item that cannot take a child is refused 422.

### Downloading a file

- `GET /api/v1/blob/{hash}`: the bytes of one attached file. Same gate as the rest (a signed-in person; an agent token is refused). The hash is 64 lowercase hex digits, else 400 `bad_hash`; no query (400 `bad_query`).
- The file is sent only while at least one item this page may show has it attached. A hash nobody stored, a file attached to nothing, and a file attached only to voided items or people records all give the same 404 `not_found`, so the route never says that a hidden file exists. It fails closed: if any live attachment of the file is on a people record (voided or not), the file is not served and is not listed anywhere, even when a visible item has it too, so attaching a person's file to a ticket reveals nothing. (Files are attached with links, never held in fields, so a sensitive field cannot carry one.)
- Headers: `Content-Type` is the stored type only for PNG, JPEG, GIF, WebP and plain text (shown inline); everything else (a PDF too, since the sandbox breaks the browser's PDF viewer), and plain text attached under a name that says markup (`.svg`, `.html`, `.js` and the like), is `application/octet-stream` with `Content-Disposition: attachment`. Always `X-Content-Type-Options: nosniff`, `Content-Security-Policy: default-src 'none'; sandbox`, `Cache-Control: private, no-store`, and `Content-Length`.
- The file name in `Content-Disposition` is the attachment's, cut to its last path part, with control and direction characters dropped, at most 120 characters, as a plain ASCII `filename` plus `filename*` (UTF-8, percent-encoded) when anything else was in it. A name can never end the header or start another.
- The file is opened without following links and must be a plain file of the size the ledger recorded, else 404. The body is streamed in small chunks, never read whole. A file over 256 MiB is 413 `too_large`. At most 8 downloads stream at once; the next gets 503 `busy` with `Retry-After`.
- The page's `inline` flag and these headers come from the same rule, so they never disagree.

Why: a permanent address is what stickers, the extension and Claude's links point at, and the page must never be a way around what Find and the sensitive-field rules keep out. A page shows only what the server sent, never sample data (RL-16).
