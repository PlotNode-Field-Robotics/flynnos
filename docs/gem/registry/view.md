---
id: @view
kind: registry
summary: `get` registry @view
spec_hash: cfc3709ae762bf59
---

# @view

The shared viewer's read side (F-024, phase 1). `get @view/sha256:<hex>` tells you what a stored file is and shows what can be shown of it, without a new tool.

```
get {"ids": ["@view/sha256:<hex>"]}          what it is, and its text
get {"ids": ["@view/sha256:<hex>/page/3"]}   page 3's text and picture URI
get {"ids": ["@view/sha256:<hex>/text"]}     all the text (a PDF page by page), for search
```

The fields: `blob`, `media` (sniffed from the bytes), `size`, `format` (`pdf`, `image`, `text`, `markdown`, `html` or `other`), `filename`, `attached` (each item and `LK` it is attached to), `bytes` (the `flynn://blob/...` URI of the raw file) and, by format:

- **PDF:** `pages`, the first pages' `text`, and `page`, the URI of page 1's picture. Read a picture with `resources/read flynn://view/sha256:<hex>/page/N?width=W`: a PNG `W` pixels wide (rounded up to 64, at most 2048).
- **Image:** `pages` 1 and the `page` URI.
- **Plain text and Markdown:** the `text` as it is, `editable` and how to `edit`.
- **HTML:** sanitised, inert Markdown made from it: scripts, styles, frames and every attribute but safe links are gone, and every character of its text that Markdown or HTML would read as markup is escaped. It is never shown live and is not editable here.

One `get` reads at most three `@view` ids (each may start the worker); the others answer `busy` with a reason, so ask again for them. Text is cut to fit `max_bytes`; `text_truncated` and `text_more` say so and where the rest is. When this box cannot render (no worker, or macOS for now) `renders` is false and `renders_note` says why.

Every page and every PDF or HTML text is made by the jailed preview worker (no network, seccomp allow list) and cached by hash, page, width and deriver version. Only files this ledger recorded are shown, and only with the read scope.

To save an edit: `upload` the new text, then plan [`revise`](gem://plan-op/revise).

Why: one viewer for tickets, the Knowledge Store and GEM pages, with Claude and Flynn reading the same pages.
