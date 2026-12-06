# FlynnOS shared viewer, part 2: editing (Dec 2026)

Research only. Nothing here is decided. Builds on `viewer.md` (same folder): viewer service in GRID, decoders in jailed workers, pdfium-render for PDF, sanitize HTML by default.
**[checked]** = I read it at the linked source on 2026-12-05. **[memory]** = general knowledge, not re-checked this round; verify before relying on it.

---

## ELI5 summary

- **Edits are "notes about a file", never surgery on the file.** Every edit is a small recorded op that TRON stores. Applying ops makes a *new* blob; the old one is still there, so undo is free.
- **PDF highlights live beside the PDF, not inside it** (like Zotero and sioyek). Press "export" to get a copy with them baked in.
- **Text, Markdown and HTML source: a built-in vim-style editor** on a rope, plus "open in my `$EDITOR`" as an escape hatch.
- **Word/Excel: edit the parts we understand, carry everything else through untouched.** Rust crates now exist that do this (`ooxmlsdk`, `umya-spreadsheet`). LibreOffice runs only in a jail, for previews and conversions.
- **Skip OnlyOffice/Collabora for now:** heavy, and AGPL or "not for production".
- **Claude edits through the same ops over MCP:** read with stable IDs → plan → preview diff → apply as one batch, which fails if the file changed underneath.

---

## 1. PDF annotation

### Types worth supporting
| Type | How it's stored in PDF | v1? |
|---|---|---|
| Highlight, Underline, StrikeOut, Squiggly | text markup, positioned by **QuadPoints** (one quad per line) [checked, MuPDF docs] | yes (squiggly optional) |
| Text (sticky note) | icon + popup; floats over the page [checked, pdfium-render] | yes |
| FreeText | text drawn directly on the page [checked, pdfium-render] | should |
| Ink | freehand strokes, an **InkList** of point lists [checked, MuPDF docs] | later (needs pen/mouse; iPhone) |
| Square/Circle/Line/Stamp/Redact | | later |

Annotations also need an **appearance stream** (how they look). Libraries regenerate it when you change an annotation [checked, MuPDF `update()` docs]. A writer that skips this produces highlights some viewers won't draw [memory].

### In the PDF vs. a separate layer
- **Zotero keeps annotations in its database, not the PDF** [checked]:
  - syncing one annotation is cheap, while rewriting the PDF means re-sending the whole file;
  - two people annotating one file can't create a file conflict;
  - annotations can be tagged and filtered.
  - Export ("Export PDF…"/"Save As…") bakes them in. Annotations already embedded in a PDF show read-only and can be imported [checked].
- **sioyek** keeps highlights, marks and portals in `shared.db`. An **`embed_annotations` command exports a copy with highlights embedded** [checked]. One user reported the extension didn't write highlights [checked, discussion #363]: test the export path well.
- **W3C Web Annotation Data Model** (Recommendation, 23 Feb 2017) [checked]:
  - annotation = body + target; targets carry **selectors** (TextQuote, TextPosition, Fragment, SVG, Range, refinement chains);
  - motivations include `highlighting`, `commenting`, `bookmarking`, `tagging`.
  - This is a good on-disk shape for the sidecar.
- **Zotero's position format**: `pageIndex` plus `rects [[x1,y1,x2,y2]…]` in PDF page space (origin bottom-left), plus `sortIndex = page|text offset|y` for ordering [checked].

**Recommendation: sidecar is the truth, PDF export on demand.** It fits FlynnOS exactly: the PDF blob never changes, annotations are small TRON records keyed by `blob_hash`, undo is per-annotation, and Claude and Flynn can't clobber each other.
- Each annotation = W3C-shaped JSON:
  - `target.source = blob:<hash>`;
  - selector = `{page, quads}` (Zotero style) refined by a **TextQuoteSelector** (exact + prefix/suffix), so a highlight can be re-anchored on a new version of the same paper.
- **Export** ("bake") = worker writes a new blob, recorded as a derived version: original + annotations.
- **Import** = read embedded annotations from a PDF into sidecar records, read-only until adopted (Zotero model).

### Writing annotations into PDF: Rust/C options
| Option | Write annotations into an existing PDF? | Licence | Notes |
|---|---|---|---|
| **pdfium-render** | **Yes.** "Creating, editing, and rendering" Highlight, Underline, Strikeout, Squiggly, Text, Ink, FreeText (plus others) [checked, source] | MIT/Apache [memory]; PDFium BSD-3/Apache [memory] | Already the viewer pick. PDFium **incremental save was broken/no-op** in a 2018 maintainer thread [checked], so assume a full rewrite. |
| **lopdf** | Low-level: load, edit object dicts, save. Has **`IncrementalDocument`** (previous bytes + appended new doc) [checked]. No annotation helpers; we'd write dicts and appearance streams ourselves | MIT [checked] | Good for **append-only export** (keeps signatures valid). |
| **pdf-writer** | Builds *new* PDFs. Annotation enum has Highlight/Underline/Squiggly/StrikeOut/Text/Link/…; **no Ink or FreeText** [checked] | MIT/Apache [memory] | Use for generating appearance streams or new PDFs, not editing. |
| **hayro / hayro-write** | hayro renders only. hayro-write converts pages of an existing PDF into XObjects/new pages; "internal crate" [checked] | Apache/MIT [checked] | Not an annotation writer. Watch only. |
| **MuPDF** | Full annotation API [checked] | AGPL or commercial [checked, viewer.md] | Avoid unless licensed. |

**Incremental vs full save** [checked, Nutrient]:
- **Incremental** appends changes and keeps **digital signatures valid**, but the file grows and old states stay recoverable.
- **Full save** is smaller and has no hidden history.
- So: use full save by default (pdfium). Offer an append-only export (lopdf) when the PDF is signed.

---

## 2. Text / code / Markdown / HTML editing

### Options
| Option | What you get | Licence | Fit |
|---|---|---|---|
| **ropey** (rope) | UTF-8 rope; µs edits on GB texts; **clones share data (~8 bytes)**, which makes snapshots/undo cheap [checked] | MIT [checked] (1.6.1; 2.0 in beta) | **Core buffer.** |
| **edtui** | Ratatui editor widget: vim normal/insert/visual, undo/redo, syntax highlight, optional system-editor hook (`Ctrl+e`) [checked] | MIT [checked] (0.11.7, Aug 2026) | **v1 widget, or a reference to fork.** "Not meant to be a standalone code editor"; docs ~40% [checked]. |
| **tui-textarea** | Simpler ratatui textarea with vim emulation example [memory] | MIT [memory] | Fallback. |
| **helix-core** | Transactions/changesets, selections, tree-sitter integration [memory] | **MPL-2.0** [checked, Debian] | **Not published as a library**: crates.io `helix-core` is a 0.0.0 placeholder [checked]. Fork or vendor only; MPL is file-level copyleft, so changed files stay MPL [memory]. Its *changeset* design (undoable, composable ops) is the model to copy for TRON. |
| **Zed crates** | Full editor | **Editor GPL, server AGPL; only GPUI is Apache-2** [checked] | Don't embed editor code. GPUI is OK if PORTAL ever wants it. |
| **tree-sitter** | Incremental parsing for highlight/folds/symbols | MIT [memory] | Already in viewer plan. |
| **Embedded Neovim** (`nvim --embed`, msgpack-RPC, UI attach) | Real vim for Flynn [memory]. RPC message shapes `[0,id,method,params]` etc. [checked] | Apache-2/Vim [memory] | **Should:** an "edit in nvim" pane; FlynnOS gets the buffer back on write. |
| **Hand off to `$EDITOR` / terminal pane** | Zero editor code | — | **v1 escape hatch:** export blob to a temp file, open `$EDITOR`, and on exit diff it and submit as one TRON op (precondition = original hash). |

### Markdown live preview
- Obsidian's Live Preview shows Markdown **syntax only around the cursor**; everything else renders [checked]. That works well in a cell grid: render styled spans from `pulldown-cmark`/`comrak` and reveal raw markers on the cursor line.
- Simpler v1: split pane (source | rendered) with scroll-sync.

### HTML editing, safely
- Edit **source** as text; preview through the viewer's existing rule (sanitized static render, or locked WKWebView with JS/network off).
- **ammonia** = allow-list sanitizer on html5ever. It guards against XSS, layout breaking and clickjacking. MIT/Apache [checked].
- Never auto-run edited HTML. A "live" preview with JS is opt-in per file.
- WYSIWYG HTML editing (contenteditable) = later; it's a big surface.

### Where undo lives
- **Keystroke undo** stays inside the editor (rope snapshots).
- **TRON records at checkpoints**: on `:w`, on focus-out or on a timer. Each record = new blob + a compact diff.
- **TRON undo** steps back one checkpoint (a pointer move). Recording every keystroke in TRON would flood history.

---

## 3. Office files (.docx / .xlsx)

### Rust crates
| Crate | Read | Write | Modify existing | Licence | Fidelity notes |
|---|---|---|---|---|---|
| **ooxmlsdk** (0.12) | ✓ docx/xlsx/pptx | ✓ | ✓ | MIT/Apache [checked] | Modeled on .NET Open XML SDK schemas. **5,477-file corpus, 5,356 round-trip cases, all passing (Jul 2026)**. Pre-1.0; no unknown-element DOM editing yet [checked]. **Best base for "touch only what we edit".** |
| **rdocx** (0.7–0.17) | ✓ | ✓ | ✓ (placeholders, regex replace, merge) | MIT/Apache [checked] | Claims round-trip preservation "Yes" vs "Limited" for docx-rs/docx-rust (self-reported). Has its own layout→PDF engine [checked]. Young; evaluate. |
| **docx-rs** (bokuweb) | writer-focused ("a .docx file writer") | ✓ | ✗ | MIT [checked] | Generating new docs only. |
| **docx-rust** | ✓ | ✓ | partly | MIT [checked] | Last release 0.1.6, Dec 2023 [checked]: stale. |
| **umya-spreadsheet** (3.0) | ✓ xlsx/xlsm | ✓ | ✓ | MIT [checked] | Reads/edits cells, styles, charts, images. Drawings/OLE "might be inconvenient" [checked]. Elixir-wrapper limits list [checked]: no .xls/.ods; macros preserved not run; pivot tables basic; charts limited to common kinds; no SmartArt/form controls/Power Query/signatures; memory heavy >50 MB. |
| **calamine** (0.36) | ✓ xls/xlsx/xlsb/ods | ✗ | ✗ | MIT [checked] | **Fast read-only:** viewer/preview and "read for Claude". |
| **rust_xlsxwriter** (0.105) | ✗ | ✓ | **"cannot be used to modify an existing file"** [checked] | MIT/Apache [memory] | High-quality **export** of new sheets. |

**What round-trips safely** (synthesis; [memory] unless noted):
- **Safe:** cell values and formulas as text, simple styles, sheet add/rename, paragraph text replace inside an existing run, comments, tracked-change insert/delete. These are edits to one XML part, with the other parts copied byte-for-byte.
- **Risky:** anything that re-flows layout (section breaks, floating images, tables with merged cells), charts, pivots, conditional formats, embedded objects, signatures (always broken by edits).
- **Not safe:** a converter round-trip (docx → our model → docx, or docx → LibreOffice → docx). Expect styling drift.
- **Rule:** never re-serialize a part we didn't edit. Keep the zip's other entries as-is (ooxmlsdk's model).

### Heavier alternatives
| Option | Licence | Weight / CM4 | Verdict |
|---|---|---|---|
| **LibreOffice headless** (`soffice --headless --convert-to pdf`) [memory] | MPL-2.0 [memory] | Big install; CPU-heavy on CM4 [memory] | **Should, jailed.** Use only for **render to PDF/PNG for the viewer** and one-way import of .doc/.xls/.odt. Real load-time bugs hit headless converters: **CVE-2024-12425** (embedded-font path traversal writes files) and **CVE-2024-12426** (`vnd.sun.star.expand` leaks env vars/INI-like files to a remote server), both on load with no user action; fixed in 24.8.4 [checked]. So: no network, throwaway profile and temp dir, read-only input, seccomp/landlock, kill on timeout. |
| **Collabora Online / CODE** | MPL-2.0 "and others" [checked, Wikipedia]; CODE is "not recommended for production" [checked] | LibreOffice core server-side, browser gets tiles via WOPI [checked]. ARM64 official since 2021; ran on a Pi 4 [checked] | **Later, optional.** Full-fidelity "rich edit in a webview on PORTAL", but a whole office server to run and secure. |
| **ONLYOFFICE Docs Community** | **AGPL-3** [checked] | Heavy server [memory]; Community has a simultaneous-connection cap (commonly cited as 20) [memory] | **Avoid** (AGPL + weight). |
| **Convert to a FlynnOS-native doc/sheet, export back** | ours | light | **Only for files born in FlynnOS.** Native doc = Markdown-ish blocks; native sheet = cells + formulas. Export via docx-rs / rust_xlsxwriter. For *foreign* .docx/.xlsx this is lossy: don't round-trip them through it. |

---

## 4. Keyboard-first UX worth copying

| Tool | Copy this |
|---|---|
| **sioyek** [checked] | Select text → `h` + letter = highlight of that **type** (types = styles you configure: yellow/underline/strike…). `gh` lists the doc's highlights, `gH` lists all docs'. Next/prev highlight, filterable by type. `dh` or `delete` in list removes. `embed_annotations` = export copy. Data in `shared.db`, plus JSON `export`/`import`. |
| **zathura** | No annotation support; it's a long-standing feature request with an unfinished branch [checked, issue #7]. Copy its navigation (viewer.md), not editing. |
| **Zotero** [checked] | DB-backed annotations; foreign embedded annotations shown read-only until imported; export-with-annotations; ordering by `page|offset|y`. Annotations can be tagged and filtered. |
| **Obsidian** [checked] | Live Preview: raw syntax shows only near the cursor. Vim mode exists in its editor [memory]. |
| **Helix/vim** [memory] | Select-then-act fits annotation well: `v` select → `h a` highlight. Use `u`/`Ctrl-r` for undo/redo everywhere, mapped to TRON when outside an editor buffer. |

**Proposed keys** (extends viewer.md's set; nothing decided):
- `v` select text in the viewer, then `h<letter>` highlight type (`ha` yellow, `hu` underline, `hs` strike…);
- `a` attach note; `gh`/`gH` list annotations; `]h`/`[h` next/prev; `dh` delete;
- `u`/`Ctrl-r` undo/redo (TRON);
- `e` edit (built-in editor), `E` open in `$EDITOR`;
- `:export` bake annotations to a new PDF.

`n` stays search-next, so notes use `a`.

---

## 5. Claude editing over MCP, safely

What current docx MCP servers do [checked]:
- **docx-mcp** (45 tools):
  - edits target a **`para_id`**, and a `validate_paraids` tool checks they're unique;
  - every edit is a **tracked change** that shows in Word's review pane;
  - edits are checked against the OOXML spec before save;
  - `audit_document` runs before handoff.
- **SuperDoc MCP:**
  - read blocks first (`nodeId` + `ref`); **refs expire after any mutation**;
  - target whole blocks by id, not by text match;
  - `changeMode: "tracked"`;
  - `superdoc_mutations` with `atomic: true` runs a batch, and selectors resolve *before* the batch runs;
  - it explicitly tells agents **not** to hand-edit XML.
- **safe-docx:** typed "surgical" `replace_text`/`insert_paragraph` that keep formatting; compare → tracked-changes output; a planning/batch tool group.

**Pattern for FlynnOS** (fits TRON's plan/apply):
1. **Read with stable addresses**:
   - text: line/byte ranges plus a content hash;
   - docx: `para_id`;
   - xlsx: `Sheet!A1`;
   - PDF: annotation id, `{page, quads, quote}`.
2. **Plan** = a list of typed ops (`replace_range`, `set_cell`, `insert_paragraph_after`, `add_highlight`…), not bytes. Each plan carries **`base = blob_hash`**.
3. **Dry-run** in a worker. The result is a **diff preview**:
   - text diff for text;
   - per-paragraph/cell diff for Office;
   - rendered before/after page for PDF.
   - Flynn (or a rule) approves.
4. **Apply** atomically through TRON. Fail if `base` ≠ current hash (no silent overwrite). The result is a new blob plus a history record attributed to Claude.
5. **Validate** after apply (re-open, schema-check, re-render page 1). If validation fails, nothing is committed.
6. **Whole-file replace** only for plain text, and only with `base` hash + diff shown. **Never** for docx/xlsx/pdf.
7. **docx option:** write Claude's edits as Word **tracked changes**, so they're reviewable in Word too. For FlynnOS's own review, TRON history is the primary record.

---

## Recommended architecture

- **One "edit service" next to the viewer service in GRID.** Same plugin table: MIME → *editor adapter*. Each adapter exposes:
  - `read(blob) → addressed model`
  - `ops schema`
  - `dry_run(blob, ops) → preview`
  - `apply(blob, ops) → new blob`
  - Adapters run in the same jailed workers as decoders.
- **TRON stores ops + resulting blob hash.** Undo = point back to the previous blob (or drop a sidecar record). Humans (keyboard) and Claude (MCP) call the *same* adapter ops; the UI just generates ops.
- **Three storage modes:**
  - (a) **in-place formats** (text/md/html): new blob per checkpoint;
  - (b) **sidecar** (PDF annotations, maybe image markup): records keyed by blob hash, baked only on export;
  - (c) **package-preserving** (docx/xlsx): ops touch only the edited XML parts and copy every other zip entry byte-for-byte.
- **Shells:**
  - PORTAL gets the full editor and annotation UI.
  - SSH/terminal gets edtui-style editing plus `$EDITOR`.
  - Web and iPhone later; iPhone is the natural home for Ink.
  - CM4/ARCADE: view plus simple text edits; Office renders route to the Mac.

## v1 / should / later

| v1 | Should | Later |
|---|---|---|
| Text/Markdown/HTML-source editor: ropey + vim keymap (edtui or fork) | Embedded Neovim pane | WYSIWYG HTML |
| `$EDITOR` / terminal-pane handoff with hash-checked save | Markdown live preview (cursor-reveal) | Ink (iPhone/pen), shapes, stamps |
| Markdown split-pane preview; HTML preview via sanitize rule (ammonia) | FreeText; re-anchor highlights onto new PDF versions via TextQuote | Collabora as optional "rich edit" on PORTAL |
| PDF sidecar annotations: highlight/underline/strike/note, W3C-shaped, keyed by blob hash | Append-only (signature-safe) export via lopdf; import embedded annotations | pptx (ooxmlsdk covers it) |
| PDF export (bake) via pdfium-render, full save | docx: paragraph text/insert/delete via ooxmlsdk; tracked-change mode for Claude | Native FlynnOS doc/sheet types with docx/xlsx export |
| xlsx: read via calamine; cell value/formula edits via umya-spreadsheet (or ooxmlsdk) | LibreOffice headless (jailed) → PDF previews of docx/xlsx; .doc/.xls/.odt import | Charts/pivots/conditional-format editing |
| MCP: read-addressed → plan → dry-run diff → atomic apply with base hash | Post-apply validation + render check | |

**Open questions** (not decisions):
- ooxmlsdk vs umya for xlsx writes: test both on Flynn's real files.
- Should Claude's docx edits default to tracked changes?
- Checkpoint cadence for TRON text history (on save only, or also on a timer)?

---

## Sources

- pdfium-render annotations: https://docs.rs/crate/pdfium-render/0.8.14/source/src/page_annotation.rs
- PDFium incremental save thread: https://groups.google.com/g/pdfium/c/IgJpPo3pUWs
- MuPDF annotation types / QuadPoints / InkList / update(): https://mupdf.readthedocs.io/en/1.28.0/reference/javascript/types/PDFAnnotation.html
- lopdf: https://docs.rs/crate/lopdf/0.41.0/source/README.md · https://docs.rs/lopdf/0.31.0/lopdf/struct.IncrementalDocument.html
- pdf-writer annotations: https://docs.rs/crate/pdf-writer/latest/source/src/annotations.rs
- hayro-write: https://docs.rs/crate/hayro-write/0.7.0
- Incremental vs full save: https://www.nutrient.io/blog/incremental-and-full-save-in-pdfs/
- W3C Web Annotation Data Model: https://www.w3.org/TR/annotation-model
- Zotero annotations in DB: https://www.zotero.org/support/kb/annotations_in_database · position format: https://groups.google.com/g/zotero-dev/c/1BZJIJ-Gd0o
- sioyek: https://sioyek-documentation.readthedocs.io/en/latest/usage.html · https://www.github.com/ahrm/sioyek/discussions/363
- zathura annotations request: https://git.pwmt.org/pwmt/zathura/issues/7
- Obsidian Live Preview: https://obsidian.md/blog/live-preview-update
- ropey: https://docs.rs/crate/ropey/latest
- edtui: https://docs.rs/crate/edtui/latest
- helix licence: https://metadata.ftp-master.debian.org/changelogs/main/h/hx/testing_copyright · helix-core placeholder: https://docs.rs/crate/helix-core/latest/source/src/
- Zed licences: https://zed.dev/blog/zed-is-now-open-source
- Neovim msgpack-RPC: https://mintlify.com/neovim/neovim/rpc-api/msgpack-rpc
- ammonia: https://docs.rs/crate/ammonia/4.1.2/source/README.md
- ooxmlsdk: https://docs.rs/crate/ooxmlsdk/0.12.0
- rdocx: https://docs.rs/crate/rdocx/0.7.0
- docx-rs: https://awesome.ecosyste.ms/projects/github.com%2Fbokuweb%2Fdocx-rs · docx-rust: https://lib.rs/crates/docx-rust
- umya-spreadsheet: https://docs.rs/crate/umya-spreadsheet/3.0.0/source/README.md · limits (Elixir wrapper): https://umya-spreadsheet-ex.hexdocs.pm/limitations.html
- calamine: https://docs.rs/crate/calamine/0.36.1
- rust_xlsxwriter: https://docs.rs/crate/rust_xlsxwriter/latest
- LibreOffice CVE-2024-12425/12426: https://codeanlabs.com/?p=1636 · https://cybersecuritynews.com/libreoffice-vulnerabilities-arbitrary-file/
- Collabora: https://en.wikipedia.org/wiki/Collabora_Online · https://www.collaboraonline.com/code/ · https://www.collaboraonline.com/blog/arm64-an-officially-supported-platform-for-collabora-online-code/ · https://help.nextcloud.com/t/howto-functional-collabora-online-collabora-code-server-on-a-raspberry-pi-4-arm64/112282
- ONLYOFFICE licence: https://helpcenter.onlyoffice.com/docs/faq/docs-community.aspx
- docx MCP servers: https://mcpservers.org/servers/securityronin/docx-mcp · https://unpkg.com/@superdoc/cli-darwin-x64@0.49.0/bin/tools/system-prompt-mcp.md · https://www.mintlify.com/UseJunior/safe-docx/introduction
