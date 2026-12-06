# FlynnOS viewer and editor: design (v1, approved F-024)

Flynn's words: everything-app `docs/source/2026-12-05-viewer-1.md`. Mockups: `docs/design/mockups/viewer-r1/`. Research: `docs/research/viewer/viewer.md`, `editing.md`.

## What it is
One viewer and editor for the whole system. Tickets open attachments in it; the knowledge store is its biggest user; GEM pages and Projects' files open in it too.

## How it works
- **A viewer service in GRID** identifies each file by its contents and makes safe, cached previews (thumbnails, page tiles, text, meshes), keyed by blob hash. Every decoder runs in a short-lived jailed process with no network and strict limits.
- **PORTAL (Mac)** draws live where it matters: smooth PDF zoom, video, 3D. ARCADE shows ready-made previews; heavy rendering happens on the Mac.
- **An edit service beside it.** Per file type: read, list allowed edits, dry-run, apply. Flynn's keys and Claude's MCP calls make the same typed edits through `plan`/`apply` and TRON. Every save is a new blob version, so undo always works.

## v1
| Type | View | Edit |
|---|---|---|
| PDF | pdfium, dark page `d` | highlight `h`, underline `u`, strike `s`, note `n`, colours `1–4`; marks stored beside the PDF; `E` exports a baked copy |
| Text / code / Markdown | syntax colour, live Markdown preview | vim editor (ropey + edtui), `:w`, `⌘E` hands off to `$EDITOR` |
| HTML | sanitized preview only | source editing |
| GEM pages | rendered Markdown, links | marks and notes; `b` favourite; favourites, recent and marked lists; marks survive regeneration |
| Spreadsheets (.xlsx) | grid | cell edits, vim style; only edited parts rewritten |
| Images, SVG, JSON Canvas | yes | later |

Later: Word paragraph edits, video on ARCADE, STL/3MF/KiCad/Gerber previews, STEP, LibreOffice previews, Collabora, iPhone ink.

## Rules
- **No approval bottleneck:** Claude's edits apply directly. A preview appears only when Flynn has the same file open; otherwise the change shows in "since you looked", with undo.
- Claude never replaces a whole Office or PDF file; it makes typed edits tagged with the file's current hash, refused if the file changed.
- Licences: no AGPL engines (MuPDF, OnlyOffice). pdfium for PDF; LibreOffice only as a jailed converter.
