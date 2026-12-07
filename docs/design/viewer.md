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

## Build order and status (F-035)
- **Order:** assets (#49, built) and attachments (#51: WP-8a built in #215; `resources/read` for blob bytes pending #222; the preview worker #55/#217 merged, its own-user layer #223 pending) come first. The **viewer/editor build (#209) follows them**, then the Knowledge Store (#207).
- **The Knowledge Store opens items in floating windows** like the ⌘T terminal, with a viewable attachment opening in the viewer on top (`ui.md` §6e).
- **PDF:** real pdfium, pinned and checked by sha256, is downloaded in CI so the PDF preview path is really tested, not skipped (F-036 #3). Release `chromium/8193` on x86_64 and aarch64.

## The preview worker (#217, WP-8b; merged)
Crate `flynnos-preview`: one job per process, the blob arrives as an open read-only file on stdin (never a path), one JSON answer comes back on stdout (at most 1 MiB, validated per media type: allowed kinds only, thumbnails must decode and be at most 256 px, text and listings capped, names cleaned of control, ANSI and bidi characters). Derivatives so far: image thumbnails (metadata dropped, GPS reported apart), zip/tar/tar.gz listings (never extracted), and PDF page count, first-page thumbnail and text of the first pages through pdfium. Results are cached by (blob hash, media type, deriver version, pdfium id); failures are not cached.

**The jail** is built before the worker reads a byte, and it fails closed (the worker exits unless the policy is in force; on macOS previews are refused for now):
- **rlimits:** address space, CPU time, file size 0, no core files, few file descriptors.
- **Seccomp allow list** (default answer EPERM, applied to every thread): read, pread64 and lseek on fd 0 only; write and writev on fds 1 and 2 only; memory calls without `PROT_EXEC`; futex; signals to itself only; clocks; getrandom; exit. No open, stat, socket, clone/fork, exec, pidfd, setsid or setpgid. It is an allow list, not a deny list.
- **Landlock** (file system, TCP, and the signal and abstract-socket scopes) is a second layer only **where the kernel has it. ARCADE's kernel has no Landlock and no Yama**, so the seccomp allow list is the main wall there; the jail probe runs on every Linux CI leg with Landlock off to cover ARCADE's case.
- **Caller side:** clears the environment, runs the worker in its own process group and kills the group at the wall-clock timeout (and after a normal exit), runs at most a configured number of workers at once, and reads the answer against the deadline.
- **Not traced on ARCADE itself:** the allow list was set by hand and checked on CI's x86_64 and aarch64 runners, not on the real box.

**Next layer (#223):** run the worker under its own user: a small systemd service or transient unit on ARCADE with `DynamicUser=yes`, `PrivateNetwork=yes`, `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`, `NoNewPrivileges=yes`, `RestrictNamespaces=yes` and a `MemoryMax=` per job. systemd namespaces work without Landlock. The caller-side API stays the same.


## Phase 1 (built, #209)
- **GRID:** `flynnos_preview::viewer` renders on demand in the jailed worker (PDF page at a width with its text, a PDF's text page by page, images at a width, HTML as sanitised Markdown); plain text and Markdown are only checked as UTF-8 and cleaned. Cached by (hash, page, width rounded to 64, deriver version, pdfium id). It is a thin adapter over `Worker`, to be pointed at the separate-uid preview service's client (#223).
- **MCP (no new tool):** `get @view/sha256:<hex>[/page/N|/text]`, `resources/read flynn://view/sha256:<hex>/page/N?width=W` (PNG). Save = `upload` + plan op `revise {link, from, blob}` (refused if the attachment no longer holds `from`; undo restores).
- **PORTAL:** a floating window (like ⌘T) opened with `o` on a ticket. Pictures are half-block cells for now (PORTAL's wgpu renderer has no image quads yet); keys `j k J K ctrl-d ctrl-u gg G + - 0 t / n N H L e esc q`; editor `i a o x dd p ctrl-s`.
- **Not yet:** PDF marks (`h u s n 1-4`, `E` export, `d` dark page), GEM pages and the Knowledge Store in this window, spreadsheets, SVG and JSON Canvas, `$EDITOR` handoff (`⌘E`), syntax colour, real image quads (kitty/GPU), smooth PDF zoom on the Mac, "since you looked" for Claude's edits, macOS jail (PDFs and pictures render on Linux/ARCADE only), shipping the worker and pdfium in the ARCADE bundle.
