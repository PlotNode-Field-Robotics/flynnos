# Knowledge Store (KS) sweep for FlynnOS

Legend: F-xxx = current (flynnos repo, post Dec 5 reset). D-xxx = pre-reset history (everything-app/docs/decisions.md), research value only. Paths are relative to /home/claude/ks-sweep/flynnos (F) or /home/claude/everything-app (EA).

## 1. Reusable code today
- **crates/flynnos-blobs** (~1.6k lines, done): content-addressed write-once store (`sha256:<hex>`, sharded dirs, fsync/rename), `Attachment` records (filename, sniffed mime, size, caption, by/when, versioned binary encoding meant to move into DISC), refcount, 30-day grace GC, size limits, previews (image thumbnails with EXIF stripped, GPS opt-in; zip/tar listing; **PDF preview deferred** to a sandboxed worker). Records are files today; spec says they become ledger events (WP-8a). Concurrency limit on previews for the 2 GB CM4.
- **crates/flynnos-links** (done): link = its own record `LK-n`, typed rules table (wording, cardinality, acyclic), derived backlink index, pure checks, namespaces (`FT-`, `url:`, `gh:`, `blob:`). Spec `docs/design/tickets-spec.md` §4: `references` (any -> `KS`, url, gh, blob; anchor allowed) and `attachment` (any -> blob, meta filename/caption). Line 43 reserves the namespace `KS-n` (also `NO-n`, `LI-n`, `EV-n`, `RM-n`); links to unregistered namespaces are refused `not_supported`.
- **crates/flynnos-items** (generic item store over DISC+TRAIL, pluggable Schema, Registry, plan/apply, query, `gem.rs`): a `KS` kind plugs in here. Kernel provenance stamps (`docs/design/kernel.md`): outside < ai_guess < research < document < owner; agent step citing an attached blob gets `document`.
- **crates/flynnos-mcp**: tools `brief/find/get/plan/apply` always loaded, plus `history/comment/claim/release`; spec adds `upload`, `show`, `attach/detach`, `capture`. Blob reads return `resource_link flynn://blob/sha256:...`. `find.text` full-text over subject/body/comments exists for tickets (spec §11.5).
- **crates/flynnosd** (-> gridd), **flynnos-ui-core / -ui-tui**, **docs/gem/** + `tools/gem-check` (registry-driven GEM pages, required on PRs).
- software repo (archived): only DISC/gate/rinzler-era crates; nothing KS-specific.

## 2. Current decisions that constrain KS
- F-008 assets are first-class core items (`AS-n`), with manuals/datasheets linked as KS items; F-004 #3; F-012 #2 (merge-safe ops: tags, links, comments, readings, attachments never conflict).
- F-019: names. Everyday things keep plain `flynnos-*` names, so crate = `flynnos-knowledge`. Ids `KS-n` reserved.
- F-012 category two levels: top level Flynn's, agents add second-level, default `unsorted`; F-014 #5 and F-015 #5: agents may change any field (reason if owner set it); F-025 only `answer` is protected.
- F-023: few general tools; plugins add op types and registries, not tools; token budgets enforced in CI (always-loaded <=5k, per tool <=600, instructions <4096 chars). KS must ride `find/get/plan/apply`, no new top-level tools beyond deferred `upload/show`.
- F-024 shared viewer/editor: one viewer service in GRID, cached previews keyed by blob hash, jailed no-network decoders, typed edits via plan/apply tagged with file hash, every save a new blob version, no approval bottleneck, marks beside PDF, GEM pages in same viewer. Licences: no AGPL (pdfium; LibreOffice only as jailed converter). Design `docs/design/viewer.md`, research `docs/research/viewer/{viewer,editing}.md`.
- F-030/F-029 remote MCP: per-client access chosen on consent page; Claude full agent (never owner), other clients read-only, scopes for Grok and bots later (`docs/design/remote-mcp.md` §6.1, research `docs/research/remote-mcp/oauth-free.md`). F-032: owner proof for owner powers.
- GEM (F-016 #4, `docs/design/ui.md` §6, `docs/gem/README.md`): GEM is generated, CI-tested docs for system things, read over `gem://plugin/section/name`; offline search via **tantivy** is the stated search engine for GEM. KS is Flynn's own content, a different corpus; relation (shared index? shared viewer?) is undecided.
- Stage 3 in README: "Knowledge base and backups: three real questions about the owner's own things get right, labelled answers."
- Security: no private data on GitHub (F-005); GPS/serials only on the box; `Sensitive<T>` never in logs/exports (spec §3).
- Sawbones/S.A.W.: one store (D-021 Q2), Sawbones uses it via MCP.

## 3. Prior research worth reusing
- EA `docs/components/01-knowledge-base.md` (D-0 brief: domains, "What oil does the Kia take?", AI-first, Claude and Grok Bots reach it). EA `docs/open-questions.md` Q3/Q4 (local-first vs Grok reachability; import of Apple Notes/manuals/receipts) still open.
- EA `docs/plans/flynnos-reset-plan.md` Stage 3: knowledge sector (facts+entities with links), blob store, `tantivy` full text, md/PDF importers, signed redaction (D-069/D-091), `rustic` backups, BEAM read API.
- EA `docs/research/backup/BACKUP.md` (D-081, D-086, D-098): size model ~7 GB y1 / 19 GB y3 / 31 GB y5, photos+manuals 85%, zstd useless on PDFs/photos, R2/B2 10 GB free tiers, restic; accepted: two USB sticks weekly swap + encrypted free cloud copy for critical set, photos NAS/local only, monthly restore drill. Drone media explicitly NOT in KS.
- EA `docs/research/2026-11-30-grok-bot.md`: Grok Bot needs public HTTPS, OAuth reported failing, bearer header is the safe path (superseded in part by F-030 per-client scopes).
- EA `docs/research/turso/GAPS.md` G20: SQLite FTS5 absent in Turso; irrelevant if tantivy is used.
- F `docs/research/projects-plugin.md` §ref nodes show KS items via the link graph; `docs/research/tickets-model.md` line 71 (assets with meters, KS holds manuals).
- F `docs/research/tool-budget/*` for MCP tool sizing; `docs/research/viewer/viewer.md` for Quick-Look-like attachment flow, pre-generating thumbnails at ingest.

## 4. Open gaps needing fresh research
1. **Search stack:** tantivy vs SQLite FTS5 vs both, plus embeddings (local small model on ARCADE vs none); hybrid ranking, index lives as a TRAIL projection? RAM budget on ARCADE; how a labelled answer (provenance) is returned.
2. **Text extraction pipeline:** PDF/Office/OCR/image captioning in the jailed worker (PDF preview is currently deferred); licence-safe crates; index-on-ingest cost.
3. **KB page model:** per-item page with index number (`KS-n`) vs doc/chunk addressing, notes/comments, anchors (links already carry `anchor`), versioning as blob versions (F-024), CRDT vs plain for notes.
4. **Agent access levels and prompt injection:** read/write tiers for Claude vs Grok read-only, redaction of secrets/others' data (D-069/D-091 is pre-reset), how KS content is fenced when returned to agents, sensitive-field handling.
5. **Backups under the reset:** does rustic/restic plan survive (D-081/D-098 are pre-reset)? How blobs, ledger and tantivy index are backed up and restored; restore drill automation; ARCADE disk sizing.
6. **Ingest/import and display casting:** Apple Notes/Photos/phone share-sheet import path (`POST /blobs`), and casting a KS page or asset sheet to a display (no prior research found anywhere; grep for cast/kiosk/airplay yields nothing relevant). Also decide whether GEM and KS share one index and viewer registry.
