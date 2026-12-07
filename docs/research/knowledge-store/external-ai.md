# Knowledge Store: external AI review round (2026-12-06)

Prompt sent to Grok, Gemini and ChatGPT via Chrome (same text to each): Flynn's rough KS ideas, the existing FlynnOS model, and three asks — (A) feedback, (B) how they would design it, (C) how they would drive it as a frontier model over our MCP. Summaries below are Claude's; full answers live in Flynn's accounts.

## Where all three agree
- **Thin search, explicit expansion.** `find` returns ids, title, short summary/snippet, score; never bodies. `get` has views (card/summary → section → full → raw), with line/page ranges for huge manuals.
- **Full text first, embeddings later and in the background.** SQLite FTS5 (BM25, column weights, trigram for part numbers) + tags + link graph. Small quantized embeddings only as an optional second index; never block ingest.
- **Content-addressed blobs, dedupe on hash.** The KB page is the index card; big binaries are referenced, never inlined.
- **Heavy work off the writer.** PDF/OCR/EXIF/archive extraction and embedding run in an async queue fed from the ledger; `apply` stays fast.
- **Notes are separate, append-only records**, so rewriting a summary never destroys field knowledge ("manual says X, turns out Y").
- **Structured "required items"** on how-to/job articles, linked to assets/tools where they exist, not free text.
- **Owner preferences** belong in `brief` automatically (pinned), not something the model has to remember to fetch.
- **Photo bulk import** = one "media bundle"/set page with many blob links, promoted to individual pages only when a photo gets notes; batches under the 200-op cap with deterministic idempotency keys.
- **Cast** needs no new tool: displays modelled as assets/targets, casting is an op (logged, permissioned, undoable). Defer until the store is solid.

## Where they differ
- **GEM vs KB.** Grok: one document store, `kind: gem | kb | …`, one index. Gemini: keep a clean line (GEM ships with the code and is versioned with releases; KB is household state in the ledger) and link across them. ChatGPT: KB is a first-class subsystem beside tickets, assets and GEM, not a replacement for any.
- **Index numbers.** Gemini argues against sequential integers as primary keys (prefer ULID/short hash + human slug). Our existing pattern (`FT-n`, reserved `KS-n`) already works with a single writer, so this mostly doesn't apply.
- **Backups.** Gemini: split tiers — core knowledge to the USB sticks; bulk media/ROMs may not fit 128 GB; zstd does nothing for jpg/zip. Grok: snapshot + manifest with the hash-chain tip so the air-gapped stick verifies on its own.

## Strongest single ideas
- **ChatGPT — "files are not knowledge":** separate the source document, the claims extracted from it, owner observations, verified procedures and execution records. Give each claim an epistemic status (source_claim, owner_observation, tested, verified, inferred, hypothesis, superseded, disputed) with citations to page/section. Make **applicability** first-class (model, hardware revision, firmware range) so a manual for the wrong revision never ranks as the answer. Avoid made-up numeric confidence; derive it from evidence. Keep controlled tags separate from free tags so the agent can't sprawl the taxonomy.
- **Gemini — `$temp` ids inside one plan** (create page, ingest blob, link, add note in one atomic batch), **multi-query `find`** (KB + assets + tickets in one call), a `blob.ingest_glob`-style op so a 165-file batch is a tiny payload, and a compact **taxonomy map in `brief`** (top tags + asset slugs) so the model doesn't invent tag names.
- **Grok — keep scope tight:** biggest risk is a second document system beside GEM; defer cast and real-time embeddings; plans are "the unit of thought".
