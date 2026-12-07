---
id: article
kind: item-kind
summary: item kind `article`
spec_hash: cb77dbf95d5bdbc1
---

# article

An article (`CDX-n`) is one thing the knowledge store knows: a manual, a job, a how-to, a reference, a note or a file with its story. Every stored file belongs to one: it is an attachment link from the article.

Fields: `title`*, `type`, `area` (where it files, like `solar.eg4`), `why`, `body` and `notes` (Markdown), `tags`, `need`, `applies` (model, hw_rev, firmware), `claims`, `pinned`, `favorite`, `extracted` (text taken out of files so search finds it).

A **claim** is `{text, mark, applies?, source?, at?}`. `mark` is `source-says`, `flynn-saw`, `tested` or `disputed`; `applies` says which model, hardware revision and firmware it holds for. A file is not the knowledge: what it says, what Flynn saw, what was tested and what is in dispute are claims.

One call writes a whole article, all or nothing: `apply {"ops":[{"op":"create","kind":"article","as":"$a","fields":{...},"links":[{"type":"relates","to":"AS-12"}]},{"op":"attach","id":"$a","blob":"blob:sha256:...","filename":"manual.pdf"}]}`. Link to assets, tickets, lists and other articles with `relates`. Update with `expected_version`.

`pinned: true` makes `brief` carry the article so every agent reads it first (Flynn's preferences). Computed on a read: `files` (versions, prunable), `links`, `touches`.

Why: F-034, F-041, F-043: a knowledge store, not a file server.

Things to know:

- An uploaded file that no article holds shows as waiting (landing and brief) and is freed by the blob garbage collector; a file always comes with an article.
- Rolling an article back restores its fields, not its files: a file detached or pruned since stays gone (the blob may already be freed).
- Text extracted from a file is searchable only while that file is attached to the article; pruning or detaching the file drops its text from search.
- Only Flynn pins or unpins an article (rule CDX-002). The brief lists who last changed each pinned article.
- Search takes at most 300 characters and 12 words; the computed file list shows up to 100 files and 20 older versions each.

