# FlynnOS shared viewer: research (Dec 2026)

Research only. Nothing here is decided. **[V]** = I checked it at the linked source on 2026-12-05. **[K]** = from general knowledge, not re-checked this round; check it before relying on it.

---

## TL;DR

- **One viewer service in GRID, with "render to bounded artifacts, cache by blob hash" as the default path.** Shells get pre-rendered tiles, pages, thumbnails and extracted text. Two exceptions:
  - interactive kinds (video, 3D orbit, live HTML) get a **native client renderer on PORTAL (Mac)**;
  - the **ARCADE/CM4 box** falls back to "poster + open on Mac" for those kinds.
- **Every decoder runs in a sandboxed worker process** with hard size, time and memory limits. Never decode in the GRID core or the UI process.
- **PDF engine: pdfium-render** (permissive, Mac/ARM binaries exist). **hayro** (pure Rust, Apache/MIT) is the one to watch for v2. **Avoid MuPDF** (AGPL) unless we buy a licence.
- **Untrusted HTML: never live by default.** Show sanitized/static HTML or a server-side snapshot. Live HTML only in WKWebView with JS and network off.
- **SSH shells:** use the kitty graphics protocol (Ghostty 1.4 and kitty), then iTerm2 OSC 1337, then sixel, then half-blocks. `ratatui-image` already does this probing.

---

## 1. Engines per format

| Format | Best pick | Alternatives | Licence | Mac / ARM Linux | Notes |
|---|---|---|---|---|---|
| **PDF** | `pdfium-render` + prebuilt PDFium | `hayro` (pure Rust); pdf.js in a webview; `mupdf` crate | pdfium-render MIT/Apache [K]; PDFium BSD-3/Apache [K]; **hayro Apache-2.0 OR MIT [V]**; pdf.js Apache-2.0 [K]; **MuPDF AGPL or commercial [V]** | bblanchon/pdfium-binaries ships macOS arm64 and linux arm64 [K, see packaging links] | hayro 0.9.0 (2026-11-02) is CPU-only and forbids `unsafe`. It does **not** yet support encrypted PDFs, blending/isolation or knockout groups, and has had no performance work yet [V]. MuPDF: the AGPL "requires releasing full source code for systems built with it", or you buy the commercial licence [V]. |
| **Images** (PNG/JPEG/GIF/WebP/TIFF/AVIF) | `image` crate with `Limits` set | `zune-image` [K] | MIT/Apache [K] | all | `Limits` (max width/height/alloc) is the built-in defence against decompression bombs [V]. |
| **HEIC** | Mac: ImageIO/CoreImage through objc2 (OS codec) [K]. Linux: `libheif` + libde265 | `libheif-rs` [K] | **libheif LGPL-3 (sample apps MIT) [V]**; libde265 LGPL [K]; HEVC patents (hardware/OS codecs on Mac avoid the question) [K] | Mac native; libheif builds on ARM [K] | Decode HEIC on the Mac where possible. On the CM4, use a sandboxed libheif worker that is dynamically linked to stay LGPL-clean. |
| **RAW** (later) | Mac: ImageIO RAW [K]. Linux: `rawler` or LibRaw [K] | `rawloader` [K] | rawler LGPL-2.1 [K]; LibRaw LGPL-2.1/CDDL [K] | | Simplest: show the embedded JPEG preview most RAW files carry [K]. |
| **SVG** | `resvg` | | **Apache-2.0 OR MIT [V]** | pure Rust | Static subset only: **no `script`, `a`, events or animation** [V]. Has guards against endless loops and stack overflows [V]. Safe for untrusted SVG by design. |
| **HTML** | Snapshot/sanitize by default; live = `wry` (WKWebView on Mac, WebKitGTK on Linux) | Servo 0.1.0 crate (Apr 2026, has an LTS track and pixel readback for headless use) [V]; Blitz [K] | wry MIT/Apache [K]; Servo MPL-2.0 [K] | Servo reportedly tested on Raspberry Pi [V, press] | Servo is early ("rough edges", incomplete web compat) [V]. Its headless pixel readback suits a GRID-side snapshotter later. |
| **Video** | Mac: AVFoundation (objc2) [K]. Linux/CM4: GStreamer or libmpv | ffmpeg | GStreamer LGPL; ffmpeg LGPL (GPL with some options); libmpv LGPL build possible [K] | CM4 = BCM2711: H.264 via V4L2 M2M [K]. Its HEVC stateless driver was **still in upstream review (v4, July 2025)**, and FFmpeg has no upstream stateless support yet [V] | v1: server-side poster frame plus duration. Play natively on the Mac only. |
| **Markdown** | `pulldown-cmark` (core), `comrak` if GFM tables/footnotes are needed | | MIT; comrak BSD-2 [K] | pure Rust | Render to cells directly: this fits the ratatui-style grid best. Raw HTML inside Markdown goes through the HTML rule (strip by default). |
| **Text/code** | `syntect` (fast, Sublime grammars) or `tree-sitter-highlight` | | MIT both [K] | pure Rust / C | tree-sitter if the Projects plugin wants structure (folds, symbols). syntect for "just colour it". |
| **JSON Canvas** | Own renderer: serde to cell or vector layout; `jsoncanvas` crate exists | | open spec (Obsidian) [V site]; check the crate licence | pure Rust | Small spec of nodes and edges. Render as a pannable diagram to SVG via resvg for previews. |
| **STL / 3MF** | `stl_io`; 3MF is zip + XML (`threemf` crate or zip + quick-xml) [K] | | MIT/Apache [K] | pure Rust | Preview = server-side offscreen render to PNG (wgpu or a tiny CPU rasteriser). Interactive = `three-d` or wgpu on PORTAL [K]. |
| **STEP** | **Foxtrot** crates (`step`, `triangulate`) | OCCT via `opencascade-rs`; FreeCAD CLI | **Foxtrot Apache/MIT [V]**; OCCT **LGPL-2.1 + Open CASCADE exception [V]** | Foxtrot pure Rust + WebGPU + wasm [V] | Foxtrot is a "proof-of-concept… some surfaces fail to triangulate", with no paid maintainer [V]. Plan: try Foxtrot, and fall back to an OCCT worker (LGPL, separate process) that tessellates to GLB. |
| **KiCad** (.kicad_sch/.kicad_pcb) | Shell out to **`kicad-cli`** in a sandboxed worker | | KiCad GPL-3 [K]; calling a CLI as a separate program keeps FlynnOS free of it [K] | KiCad has Mac + ARM Linux builds [K] | The CLI has `sch export svg/pdf`, `pcb export svg/pdf/gerbers/step/glb`, and a "PCB render" command (KiCad 9) [V partly; exact render syntax not shown on the page]. Heavy for the CM4: render on the Mac/GRID host. |
| **Gerber** | `gerber_parser` + own tessellation into SVG/wgpu | `gerber_viewer` (egui-only, rendering limits: no thermal primitive, additive exposure only, arcs capped at 32 pts) [V]; gerbv (GPL) [K]; tracespace (JS) [K] | check crate licences | pure Rust | Or simpler: `kicad-cli`/gerbv to SVG, then resvg. |
| **DXF** | `dxf` crate to SVG paths, then resvg | | MIT [K] | pure Rust | 2D only. |
| **FreeCAD** (.FCStd) | It's a zip: show the embedded thumbnail PNG [K]. Full view = FreeCAD CLI export to STEP/STL (LGPL) in a worker | | | | "Later". |
| **Fusion exports** | Treat as STEP/STL/3MF/DXF (Fusion exports these) [K] | | | | No native .f3d. |

---

## 2. Media in SSH terminals (Ghostty/kitty)

- **Kitty graphics protocol** (spec: sw.kovidgoyal.net). **Ghostty 1.4 (Oct 2026) claims full kitty-protocol coverage**, including animation and relative placements [V]. **Unicode placeholders** work for kitty ≥0.28 and Ghostty [V]: images live in cells, so they survive scroll, tmux and ratatui redraws. **Primary target.**
- **iTerm2 inline images (OSC 1337):** iTerm2, WezTerm, Warp, Tabby, VSCode [V].
- **Sixel:** foot, Windows Terminal, st+patch [V]. Ghostty has no sixel (open discussion) [V discussion link].
- **Fallback:** half-blocks or chafa [V].
- **tmux** needs `allow-passthrough on`. The old kitty protocol does not work under tmux [V].
- **Crate:** `ratatui-image` handles kitty, sixel, iTerm2 and half-blocks with protocol probing [K; docs linked]. It fits our ratatui-style grid exactly.
- **Bandwidth over SSH:** the server sends **already-bounded PNG tiles** sized to the terminal's cell pixel size. Never send the original blob.

---

## 3. Prior art worth copying

| Tool | Steal this |
|---|---|
| **zathura** [K] | vim keys: `j/k` scroll, `J/K` page, `gg/G`, `/` `n/N` search, **`f` link hints** (follow links by typed label), `s`/`a` fit width/page, `r` rotate, `d` dual-page, `Tab` index/TOC, `:` command line. |
| **sioyek** [V] | **Marks** `m<letter>` / `` `<letter> `` (lowercase = per doc, **UPPERCASE = global, persist**). **Portals** (`p` links two places; helper window shows the target). **Ruler/visual line** moved with `j/k`. Search within a page range `<b,e>term`. Bookmarks `b`/`gb`/`gB`, highlights `h<letter>`/`gh`/`gH`. **`:` command palette that shows each binding.** Global marks/highlights map well to knowledge-store backlinks. |
| **imv** [K] | `h/l` prev/next file, `+/-` zoom, `x` close, `f` fullscreen. Simple and fast. |
| **mpv** [K] | `Space` pause, `←/→` seek 5s, `↑/↓` 60s, `[`/`]` speed, `,`/`.` frame step, `m` mute, `s` screenshot. These keys are universally known; reuse them as-is. |
| **Quick Look** [K] | **`Space` peeks / `Space` closes**, arrows move between selected items, one-key "open in full app". This is the ticket-attachment flow. |
| **yazi / lf** [V/K] | **Async preview with cancellation** on cursor move. Previewer = per-MIME **plugin** (yazi Lua). Auto-detect the terminal image protocol in priority order [V]. lf: previewer is just a script that prints to the pane [K]. Copy the model: *MIME → previewer → bounded output*. |

**Proposed unified binding set:**
- `Space` peek/close
- `j/k` and `J/K` scroll/page
- `h/l` prev/next attachment
- `/` `n` `N` search
- `f` hints
- `m`/`` ` `` marks
- `+ - = 0` zoom/fit/reset
- `o` open native
- `y` copy blob hash/link
- `:` palette
- mpv keys inside video

---

## 4. Architecture options

### A. One viewer service in GRID (server-side render, cache by blob hash)
- **Input:** `(blob_hash, kind, params{page, zoom, tile, cell_px, theme})`. **Output:** bounded artifacts: thumbnail, page/tile PNG (or AVIF), extracted text, outline/TOC, metadata, SVG, GLB.
- **Cache key:** `hash(blob_hash, renderer_id, renderer_version, params)`. It is content-addressed, so it never goes stale and can be shared across shells. Bump `renderer_version` to invalidate.
- **Pros:** one implementation; every shell (PORTAL, LAN web, SSH, iPhone) gets the same result; the cache is shareable; untrusted decoding happens in one hardened place.
- **Cons:** interactivity (smooth 3D orbit, video, live HTML) is poor; on the CM4 the render CPU is limited.

### B. Client-side renderers per shell
- **Pros:** best interactivity and GPU use on the Mac.
- **Cons:** N implementations, N attack surfaces; the CM4, web and SSH shells can't run most of them.

### Recommendation: **A as the backbone + thin native "interactive" tier on PORTAL**
- **GRID viewer service:**
  - Owns MIME sniffing (by magic bytes, never by extension) → renderer registry (yazi-style plugin table) → bounded outputs.
  - Every shell asks it first.
  - For the LAN web view, it can also serve sanitized HTML, SVG and pdf.js-ready bytes.
- **PORTAL (Mac) may upgrade** to native, given the same blob:
  - AVFoundation for video;
  - wgpu for 3D (GLB that GRID produced from STEP/KiCad);
  - pdfium for smooth zoom;
  - WKWebView (locked down) for HTML.
- **ARCADE (CM4):** consumes tiles and posters. Heavy renders (KiCad, STEP, big PDFs, video posters) should run on whichever GRID node is strongest. The CM4 is only an endpoint, so jobs get routed to the Mac when it is online, and the CM4 queues or shows "pending" otherwise.
- **Terminals:** GRID sends cell-sized tiles; the shell encodes them with ratatui-image.

### Security (untrusted files)
1. **Process isolation:**
   - each decoder family runs in a short-lived worker process;
   - Linux: seccomp + landlock, no network, read-only blob fd in, bounded pipe out [K];
   - Mac: a separate sandboxed helper (App Sandbox / XPC) [K].
   - Pure-Rust decoders (resvg, hayro, image, pulldown-cmark) are lower risk but still run in workers to bound memory and time.
   - A wasm sandbox (wasmtime) for pure-Rust decoders is an optional extra layer [K].
2. **Budgets per job:**
   - max input bytes;
   - max decoded pixels (`image::Limits`) [V];
   - max pages rendered per request;
   - wall-clock timeout;
   - RSS cap (rlimit/cgroup);
   - max output bytes;
   - kill on breach, then cache a `failed(reason)` entry so the job is not retried in a loop.
3. **Zip-family bombs** (3MF, FCStd, DOCX-ish): cap entry count, total uncompressed size and compression ratio before extracting.
4. **HTML:** default = sanitized static render (strip scripts, iframes and remote URLs) or a Servo/WebKit snapshot made with network off. Live view = WKWebView with JS disabled, a custom-scheme loader that serves only the blob, and every network request denied [K].
5. **SVG:** resvg ignores script and links [V]. Never hand untrusted SVG to a browser engine.
6. **PDF:** no JS execution (PDFium JS is off unless enabled; hayro has none) [K]. Strip outbound links into hint-confirm.
7. **External CLIs** (kicad-cli, FreeCAD, gerbv) run in the same jailed worker with a temp dir and no network.

### CM4 performance notes
- 4× Cortex-A72 and a VideoCore VI with Vulkan 1.x via v3dv, so wgpu can work [K].
- Pre-generate thumbnails and page 1 at ingest time (when a ticket gets an attachment) so the CM4 never renders on the hot path.
- Use tile-based PDF zoom (256 or 512 px tiles), and only render visible tiles.
- Video: H.264 has hardware decode; HEVC is unreliable upstream [V]. Prefer H.264 posters/transcodes made by the Mac.

---

## 5. v1 format list

| Must (v1) | Should (v1.x) | Later |
|---|---|---|
| PDF (pdfium) | HEIC (Mac native, libheif worker on Linux) | RAW (embedded preview first) |
| PNG/JPEG/GIF/WebP | HTML (sanitized static + locked WKWebView) | Live HTML via Servo snapshotter |
| SVG (resvg) | Video (poster + duration everywhere, AVFoundation playback on Mac) | Video playback on CM4 / web |
| Markdown (pulldown-cmark → cells) | STL/3MF (poster + Mac orbit) | STEP (Foxtrot, OCCT fallback) |
| Text/code (syntect) | KiCad sch/pcb (kicad-cli → SVG) | FreeCAD (thumbnail, then CLI export) |
| JSON Canvas (own renderer) | Gerber (→ SVG), DXF (→ SVG) | Fusion-specific formats |
| "Unknown" fallback: hex/strings + metadata + `o` open native | Terminal images (kitty → iTerm2 → sixel → blocks) | iPhone native renderers |

**Open questions for later** (not decisions):
- Accept pdfium's C++ attack surface (in a jail), or wait for hayro?
- Should heavy renders queue for the Mac when the Mac is offline, or does the CM4 attempt them?
- Show PDFs with JS-free links as a hint-confirm step?

---

## Sources

- hayro: https://docs.rs/crate/hayro/latest · https://github.com/flxzt/hayro (fork) · https://docs.rs/crate/hayro/0.7.0/source/README.md
- PDFium binaries: https://fr.github.com/bblanchon/pdfium-binaries · https://www-1.nuget.org/packages/bblanchon.PDFium.macOS · https://pypdfium2.readthedocs.io/en/stable/platforms.html · https://docs.rs/crate/pdfium/latest
- MuPDF licence: https://mupdf.readthedocs.io/en/1.27.0/license.html · https://docs.rs/crate/mupdf
- resvg: https://raw.githubusercontent.com/linebender/resvg/main/README.md · https://github.com/linebender/resvg · https://linebender.org/blog/tmix-10/
- libheif licence: https://www.sidefx.com/docs/houdini/licenses/libheif.html · https://github.com/libvips/libvips/issues/671
- image crate Limits: https://docs.rs/image/0.24.6/image/io/struct.Limits.html · https://docs.rs/crate/image/0.25.1/source/tests/limits.rs
- Servo crate: https://byteiota.com/servo-0-1-0-ships-on-crates-io-embeddable-rust-browser/ · https://simonwillison.net/2026/Apr/13/servo-crate-exploration/ · https://servo.org/
- wry: https://github.com/tauri-apps/wry · https://docs.rs/crate/wry/0.57.0
- Foxtrot (STEP): https://github.com/Formlabs/foxtrot · https://mattkeeter.com/projects/foxtrot
- OCCT licence: https://dev.opencascade.org/doc/overview/html/occt_public_license.html · https://spdx.org/licenses/OCCT-exception-1.0.html · https://github.com/mkovaxx/opencascade-rs
- KiCad CLI: https://docs.kicad.org/9.0/en/cli/cli.html · https://docs.kicad.org/10.0/en/cli/cli.pdf
- Gerber crates: https://docs.rs/crate/gerber_viewer/0.4.4 · https://docs.rs/crate/gerber_parser/0.5.0 · https://docs.rs/crate/gerber-types/0.5.0/source/README.md
- JSON Canvas: https://jsoncanvas.org/ · https://obsidian.md/blog/json-canvas/ · https://docs.rs/crate/jsoncanvas/latest
- CM4/Pi4 HEVC driver status: https://lkml.indiana.edu/hypermail/linux/kernel/2507.0/01241.html · https://kernel.org/doc/html/v7.0/userspace-api/media/v4l/dev-stateless-decoder.html
- Kitty graphics protocol: https://sw.kovidgoyal.net/kitty/graphics-protocol/
- Ghostty 1.4 kitty graphics: https://alternativeto.net/news/2026/10/ghostty-1-4-brings-full-kitty-graphics-support-and-performance-and-memory-improvements/ · https://ghostty.org/docs/features · sixel discussion https://github.com/ghostty-org/ghostty/discussions/2496
- ratatui-image: https://docs.rs/crate/ratatui-image/latest
- yazi image preview + plugins: https://yazi-rs.github.io/docs/image-preview · https://yazi-rs.github.io/docs/plugins/overview
- sioyek: https://sioyek-documentation.readthedocs.io/en/latest/usage.html · https://sioyek-documentation.readthedocs.io/en/latest/commands.html · https://github.com/ahrm/sioyek
- zathura, imv, mpv, Quick Look, lf bindings: general knowledge [K]; verify against their man pages before copying the keymap.
