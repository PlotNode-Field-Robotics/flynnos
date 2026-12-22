---
id: @view
kind: registry
summary: What a stored file is, and the text and pages that can be shown from it
spec_hash: cfc3709ae762bf59
---

# @view

The shared viewer. It says what a stored file is and shows what can be shown of it: its text, or its pages, without a new tool. Use it to read an attachment.

## What comes back

The id is `@view/sha256:<hex>` (64 hex characters, from an `upload` or an attachment row). An attachment row names the file once, as `blob`, and `@view/` plus that blob id opens it. The blob id as other answers name it works after `@view/` too: `@view/blob:sha256:<hex>`, `@view/flynn://blob/sha256:<hex>` or the bare hex, in either case. Add `/page/N` for page N, or `/text` for all the text. Only files this ledger recorded are shown, and only with the read scope.

The answer has `blob`, `media` (read from the bytes), `size`, `format` (`pdf`, `image`, `text`, `markdown`, `html` or `other`), `filename`, `attached` (each item and `LK` link it is attached to) and `bytes`, the `flynn://blob/...` address of the raw file. By format:

- PDF: `pages`, the first pages' `text`, and `page`, the address of page 1's picture.
- Image: `pages` 1 and `page`.
- Plain text and Markdown: `text` as it is, `editable` and how to `edit`.
- HTML: sanitised, inert Markdown. Scripts, styles, frames and every attribute but safe links are gone. It is never shown live and is not editable here.

A picture is read with `resources/read` on `flynn://view/sha256:<hex>/page/N?width=W`: a PNG `W` pixels wide, rounded up to 64, at most 2048. Text is cut to fit `max_bytes`; `text_truncated` and `text_more` say so. A page or text of a format that has none gets a `view` with `kind: "error"` and a reason.

When this box cannot render (no worker, or macOS for now), `renders` is false and `renders_note` says why. Pages and PDF or HTML text are made by a jailed preview worker with no network, and cached.

One `get` reads at most three `@view` ids. The others answer `busy`: ask again for them. An id that is not a stored blob is listed under `not_found`. An `@view` id that does not have this form answers with a `view` of `kind: "error"` that says what the form is.

To save an edit: `upload` the new text, then plan a [revise](../plan-op/revise.md).

## Example

```
get {"ids": ["@view/sha256:<hex>", "@view/sha256:<hex>/page/3"]}
```

## See also

- [upload](../mcp-tool/upload.md): store a file
- [revise](../plan-op/revise.md): save an edited text
- [get](../mcp-tool/get.md): how a lookup list is read
