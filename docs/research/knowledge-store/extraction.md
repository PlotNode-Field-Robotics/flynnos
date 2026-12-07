# Knowledge Store extraction (CM4 8 GB, aarch64, offline, Rust-first)
Legend: [V] verified from a fetched page; [K] background knowledge, not re-verified; [E] estimate, benchmark on the CM4.

## PDF text
- **pdfium-render**: use it (already chosen). Exposes per-page text, segments, char boxes, search [V: https://github.com/ajrcarey/pdfium-render]. Pdfium is not thread-safe; the crate mutex-serialises, so run one pdfium per worker process [V]. Better than lopdf on complex fonts and malformed files [V: https://dev.to/hiyoyok/lopdf-vs-pdfium-in-rust-what-i-learned-building-a-pdf-app-233b]. Pdfium is BSD-3/Apache-2.0 [K].
- **lopdf**: metadata/structure only (Info, XMP, page count, encryption flag, attachments). **pdf-extract** (lopdf-based): skip.
- Rule: if a page has <~20 chars of text but a large image, mark `needs_ocr`. Store text per page.

## OCR
- **Tesseract 5** (leptess/C API, Apache-2.0 [K]): best open choice for printed 300 dpi scans; weak on skew, stamps, handwriting. [E] ~5-20 s/page on one A72 core with `tessdata_fast`; `best` models 2-3x slower. Parallelise per page, OMP_THREAD_LIMIT=1, at most 3 workers. Gives TSV word boxes + confidence.
- **ocrs** (pure Rust, MIT OR Apache-2.0): README says "early preview", "expect more errors than commercial OCR engines", Latin only; speed not stated [V: https://github.com/robertknight/ocrs]. Experiment only.
- **PaddleOCR/RapidOCR ONNX models** via young Rust wrappers ([ocr-rs](https://docs.rs/crate/ocr-rs/latest), [rusto-rs](https://docs.rs/crate/rusto-rs/latest)): Apache-2.0 [K], good on photos/labels/diagrams; crate maturity unverified. Run a bake-off.
- Skip docTR/EasyOCR/Surya (Python/torch; Surya GPL [K]).
- Flow: pdfium raster at 300 dpi, greyscale, Tesseract fast; if mean conf <60 rerun with `best` and alternate psm. Surface low-confidence OCR in UI; old handwritten deeds will stay poor.

## Office
- docx/pptx/odt: zip + quick-xml natively (`w:t`, headers, comments, docProps). A small own extractor is easier to jail than docx crates [K].
- xlsx/xls/ods: `calamine` (MIT) [K]; cap rows/cols.
- Legacy .doc/.xls/.ppt/.rtf, or native failure: LibreOffice headless convert (MPL-2.0 [K]) in jail, concurrency 1, hard timeout/cgroup memory cap, throwaway profile dir, read-only input. [E] 5-30 s per file.
- Embedded images become child objects.

## Images, diagrams
- EXIF: `kamadak-exif` (BSD-2) or `nom-exif` (MIT, adds HEIC) [K]; GPS, datetime, camera, orientation. XMP via quick-xml. `imagesize`, `image::Limits` against decompression bombs, `image_hasher` for near-dupes.
- Diagrams: OCR with sparse-text psm; SVG text via roxmltree; KiCad/Eagle files are text, index symbols/nets.

## Archives
Listing only by default (`zip`, `tar`+flate2/xz2/zstd, `sevenz-rust` [K]): path, size, mtime, CRC, names indexed. Optional recursion with caps: depth 3, 2 GiB expanded, 100k entries, ratio guard, zip-slip/symlink rejection, stream in memory/tmpfs. Encrypted: flag, never guess.

## 3D-print
- STL (`stl_io`/`nom_stl` [K]): bbox, triangles, volume, area, watertight check.
- 3MF: `lib3mf` 0.1.7 is MIT, pure Rust, but pre-1.0 and its README says largely Copilot-written [V: https://docs.rs/crate/lib3mf/latest]. Prefer own quick-xml on `3D/3dmodel.model` plus slicer config files [K]: Prusa `Metadata/Slic3r_PE.config`, Bambu/Orca `Metadata/project_settings.config` + `slice_info.config`, thumbnails.
- G-code: stream only first/last ~200 lines for slicer comments (generator, est. time, filament used, layer height, nozzle, appended config block; Cura `;TIME:`, `;MINX`). Optional capped streaming bbox. `.bgcode`: libbgcode is AGPL [K], so hash only or parse yourself.
- STEP: index header text only.

## Firmware and ROMs
- Always: SHA-256 (id) plus CRC32/MD5/SHA-1 (DAT keys), size, entropy, magic sniff (`infer`).
- Firmware: strings extraction (capped), ELF via `goblin`, ESP32 app descriptor, MCUboot/uImage/UF2/Intel HEX headers, ARM vector table; carve-list embedded squashfs/gzip/LZMA, no auto-unpack [K].
- ROMs: native headers for iNES, SNES, GB/GBA, Mega Drive, N64 (byte-order variants); PSX via iso9660 `SYSTEM.CNF`. Also hash with copier headers stripped.
- Offline ID: local DAT snapshot (No-Intro/Redump/TOSEC) in SQLite keyed by CRC32+size / SHA-1, loaded by user import (side-load), not network. Redistribution terms unverified, so let the user import DATs. Store `identified_as`, `dat_version`, `match_kind`. Never execute/emulate.

## Captioning
Feasible only as opt-in idle work. Moondream on a Pi 5: 8 s (0.5B) to 20 s (2B) best case, 30-45 s extra for images >512x512, up to 90 s, nearly 7 GB RAM with a desktop [V: https://core-electronics.com.au/guides/raspberry-pi/getting-started-with-moondream-on-the-pi-5-human-like-computer-vision/]. CM4 is slower [E]. Candidates: Moondream 0.5B, SmolVLM-256M/500M (Apache-2.0 [K]) via llama.cpp subprocess. Better first step: MobileCLIP/SigLIP embeddings (~1 s/image [E]) for semantic photo search. Mark output `ml_generated` with model id/version; run one at a time with >3 GB free RAM.

## Queueing (don't starve the single writer)
- Split extract from commit: workers are stateless, emit JSON/text results; one committer owns the writer and commits in batches (50-200 docs or 250 ms). Extractors never hold a write transaction.
- Durable job table (separate `jobs.db` to avoid contention): id, object_hash, stage, extractor, extractor_version, priority, state, attempts, lease_until, error. Lease claims; crash = lease expiry = retry (3 max, then visible `failed`).
- Lanes: P0 fast/cheap (hash, metadata, text PDFs, EXIF), P1 OCR/LibreOffice, P2 re-extraction/captions. Reserve P0 capacity; cap heavy lanes at 2-3 procs, cgroup CPU weight and memory limits per worker.
- Backpressure: bounded channel to committer; pause claiming when deep; pause P1/P2 on thermal throttle or interactive load.
- Staged results: object searchable after P0, OCR text lands later as extra rows. Dedupe by content hash.

## Re-extraction
- Key derived data by (object_hash, extractor_id, extractor_version, config_hash); never overwrite; swap `current` pointer after the new row commits so search never blanks; GC old.
- Extractors declare semver + output schema version; a stale scanner enqueues P2 jobs in rate-limited batches. Originals are immutable (keep them).
- Per-object extraction_report (durations, confidence, warnings) enables targeted reruns (e.g. only pages with OCR conf <70). Bump `index_epoch` for tokenizer changes and reindex from stored text.

## Jail
One extractor per process, fresh or recycled after N files; no network namespace, seccomp allowlist, landlock/read-only input, tmpfs output cap, RLIMITs, wall timeout, text cap ~5 MB with `truncated`. Treat output as untrusted (prompt injection). CI `cargo deny` blocking AGPL/GPL.

## Recommended pipeline
1. Ingest: stream to content-addressed store, hash, sniff by magic.
2. P0 native extractors per type (pdfium text + lopdf meta; quick-xml/calamine; EXIF; archive list; STL/3MF/G-code; firmware/ROM headers + DAT lookup).
3. P1: Tesseract on `needs_ocr` pages and text-bearing images; LibreOffice for legacy Office.
4. P2 opt-in: CLIP embeddings, then VLM captions.
5. Single committer batches to DB + FTS; versioned derived data + stale scanner.
6. Before locking OCR, bake off Tesseract vs PaddleOCR-ONNX vs ocrs on your own deeds/diagrams.

## Risks
- OCR throughput: big scan batches take hours on a CM4; [E] figures unverified.
- Pdfium/LibreOffice attack surface; jail mandatory.
- ocrs, Rust Paddle wrappers, lib3mf are young; do not make load-bearing without tests.
- Archive/mesh/image bombs need hard caps.
- DAT redistribution terms; keep hash-only, user-imported.
- Captioning RAM can OOM an 8 GB CM4; default off.
- Many [K]/[E] items were not verified (several searches returned only links); confirm crate licences/versions and benchmark before committing.
