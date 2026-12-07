# Knowledge Store search stack (CM4 8 GB, aarch64, Rust, offline)

Evidence tags: [S] = from a fetched source (linked); [E] = my estimate/extrapolation, NOT measured. I found no published CM4 (Cortex-A72) numbers for any of this; measure before committing.

## 1. Lexical: tantivy vs SQLite FTS5 vs both

| | tantivy | SQLite FTS5 (rusqlite) |
|---|---|---|
| Licence | MIT [S: [tantivy README](https://raw.githubusercontent.com/quickwit-oss/tantivy/main/README.md)] | public domain (SQLite); rusqlite MIT |
| Ranking | BM25, phrase/boolean, configurable tokenizers [S] | bm25() with per-column weights, k1=1.2, b=0.75 fixed [S: [FTS5 docs](https://sqlite.org/fts5.html)] |
| Facets | Native faceted search, hierarchical facet fields, aggregations, fast fields [S] | None native; do tags/categories as join tables + GROUP BY [E] |
| Storage model | Own segment dir, mmap, startup <10 ms [S] | Lives in the same SQLite file/projection DB |
| Rebuild from ledger | Delete dir, re-index; multithreaded incremental indexing [S] | `INSERT INTO ft(ft) VALUES('rebuild')` for external-content tables; or drop DB and replay [S] |
| Index size | Not found in sources | 1636 MiB email -> 743 MiB (detail=full), 340 MiB (column), 134 MiB (none) [S] i.e. ~45% of text at full detail |
| Extra | Needs separate store for metadata/filters; segment merge tuning | Transactional with metadata; one dependency; contentless/external-content options [S]; trigram tokenizer for substring matching [S] |

Caveat on tantivy: README says nothing about aarch64 SIMD (SSE2 compression note only) [S], so expect it to work on stable Rust but possibly on a scalar path; verify by building on the CM4. Tantivy claims ~2x Lucene on the author's benchmark, "your mileage WILL vary" [S].

"Both" doubles the sync surface (two projections to keep consistent with the ledger) for no gain at this scale. Not recommended.

Scale check [E]: 10k-100k KB pages at ~5 KB = 50-500 MB text; add extracted PDF/manual text (guess 100-500 MB). At FTS5's ~45% full-detail ratio that is roughly 0.1-0.5 GB index, tiny next to NVMe and well inside RAM page cache. Either engine handles this with millisecond queries; the choice is about simplicity and facets, not speed.

## 2. Embeddings on a CM4

Runtime options:
- **fastembed-rs**: Apache-2.0, ONNX Runtime (ort) + HF tokenizers; ships bge-small-en-v1.5 (default), MiniLM, nomic-embed, quantized variants; candle backend used only for a few models (Qwen3, Nomic v2 MoE). aarch64 not mentioned on its page [S: [fastembed README](https://docs.rs/crate/fastembed/5.17.1/source/README.md)]. Caveat [E]: ort downloads/links a prebuilt onnxruntime binary by default; for an offline reproducible build, vendor or build it yourself and confirm an aarch64 Linux binary exists.
- **candle**: pure Rust, no native runtime, but slower on CPU than ORT with int8 kernels [E].
- Model: bge-small-en-v1.5 int8 ONNX exists, MIT licence [S: [zeroshot/bge-small-en-v1.5-quant](https://huggingface.co/zeroshot/bge-small-en-v1.5-quant)]. 384 dims, ~33M params, 12 layers [E, from model card knowledge]. all-MiniLM-L6-v2 is 6 layers/22M, ~2x cheaper, weaker retrieval [E]. nomic-embed is 137M params (768 dims), ~4x bge-small cost, needs prefixes [E]; check each model's licence (nomic-embed-text v1.5 is Apache-2.0 from memory, unverified here).

Only hard throughput data found: on a Raspberry Pi 5 (4x A76) all-MiniLM-L6-v2 over 128-token windows via ONNX Runtime embedded 1,745 windows in 72.9 s FP32 and 41.6 s dynamic INT8, i.e. ~24 and ~42 windows/s [S: [arXiv 2611.06498](https://arxiv.org/pdf/2611.06498)]. The same paper's BGE-M3 (568M params) took 1,725 s for 950 passages (~0.55/s) [S]; that model is far too heavy.

CM4 extrapolation [E]: A72 is roughly 1.5-2.5x slower than A76 per core, so MiniLM-L6 int8 ~15-25 windows/s, bge-small int8 ~7-12 windows/s, single short query ~50-150 ms. Contention: the same paper saw embedding next to an LLM cut decoding 64-74% during full-speed indexing [S], so run bulk embedding as a throttled/background job.

Corpus cost [E]: 150k chunks (50k pages x 3) with bge-small ~3.5-6 h one-time on the CM4; 500k chunks ~12-20 h. Photos/PDF binaries are not embedded; only extracted text. Incremental embedding per new page is trivial.

## 3. Vector index options

| Option | Licence | Notes |
|---|---|---|
| Brute force over int8/f32 array (own Rust, SIMD, mmap) | yours | No dependency; recall 100% |
| sqlite-vec | MIT/Apache-2.0 dual [S: [Mozilla Builders](https://builders.mozilla.org/project/sqlite-vec/)] | Brute-force only, no ANN [S: [Bambini](https://marcobambini.substack.com/p/the-state-of-vector-search-in-sqlite)]. 100k x 384-d f32: 68 ms/query on M1 Pro [S]. Pre-1.0; page metadata shows last modification 2024-11-25 [S]; rusqlite loads it as a C extension |
| usearch | Apache-2.0 [S: [repo](https://github.com/unum-cloud/usearch)] | HNSW, i8/f16/bf16 quant, mmap `view`, filtered search with predicate during traversal [S: [Rust README](https://docs.rs/crate/usearch/2.25.2/source/rust/README.md)]. C++ core via cc build; ARM listed via NEON/SVE posts, not explicit [S] |
| hnsw_rs | MIT or Apache-2.0 [S: [docs.rs](https://docs.rs/crate/hnsw_rs/latest)] | Pure Rust, filter during search, v0.3.4 (2026-02-28); graph not mmapped, only vector data [S] |
| LanceDB | Apache-2.0 (from memory; docs.rs page did not state) | ~70 normal dependencies [S: [docs.rs](https://docs.rs/crate/lancedb/latest)], Arrow stack. Too heavy for a CM4 single-writer ledger design [E] |

Brute-force budget on A72 [E]: scaling the 68 ms M1 figure by ~4-6x gives ~0.3-0.4 s per 100k f32 384-d vectors; int8 with NEON dot products should be 2-4x better. At 150k chunks that is ~0.2-0.5 s per query, acceptable; at 500k+ chunks ANN (usearch/hnsw_rs) becomes worthwhile.

Vector storage [E, arithmetic]: 384-d int8 = 384 B/chunk -> 150k = 58 MB, 500k = 192 MB; f32 is 4x that. HNSW graph adds ~100-200 B/vector. All trivially RAM-resident on 8 GB.

## 4. Hybrid ranking

Use Reciprocal Rank Fusion: score = sum 1/(k + rank_i), k=60 conventional. It needs no score normalization (BM25 scores and cosine are incomparable) and no tuning, which suits a small offline box. Run FTS top-50 and vector top-50, fuse, return top-N. Apply facet/tag filters as SQL pre-filters on both legs (usearch/hnsw_rs support in-traversal filters [S]; brute force just filters rows). Cross-encoder reranking exists in fastembed (bge-reranker-base) [S] but is too slow for A72 interactive use [E]; skip.

## 5. Do we need embeddings at all?

Corpus is mostly manuals/PDFs plus structured KB pages with tags and links. For this, lexical search with good tokenization (stemming, part-number-friendly tokenizer, optional trigram for model numbers [S]), tag boosts and link-graph signals will answer most queries; embeddings help with vocabulary mismatch ("battery won't charge" vs "charge fault"). Recommend shipping lexical first, embeddings as an optional second projection behind the same query API. I did not find a source quantifying hybrid-vs-BM25 gains for this kind of corpus; test on your own query set.

## 6. Projection from the ledger

Treat every index as disposable: `search.db` (FTS5 + facet tables + vector blob table) records `last_applied_ledger_seq`; on startup replay from that seq; on schema/tokenizer/model change, build into a new file and atomically swap. FTS5 external-content + `rebuild` [S] makes lexical rebuild a single statement; embeddings are the expensive part (hours), so store them keyed by (content hash, model id) so a lexical rebuild never re-embeds. Single writer = projection worker only; readers open read-only (WAL).

## 7. Recommended stack

1. **SQLite FTS5 via rusqlite (bundled feature)** as the lexical + facet + metadata projection. Tags/categories/links as normal tables; facets are GROUP BY counts. MIT/public-domain, one dependency, atomic with metadata, easy rebuild.
2. **Phase 2 (optional): bge-small-en-v1.5 int8 via fastembed-rs/ort**, 384-d int8 vectors stored in a SQLite BLOB table plus an mmapped flat array, brute-force NEON dot-product search. Move to usearch (Apache-2.0, filtered search, mmap view) only past ~500k chunks or if p95 > ~500 ms.
3. **RRF (k=60)** over FTS top-50 + vector top-50.
4. Avoid: LanceDB (heavy), sqlite-vec as a hard dependency (pre-1.0, stale), nomic-embed/bge-m3 (too slow on A72), tantivy-and-FTS5 together.

Why not tantivy: its real advantage is native faceting/aggregations and raw speed, but at <1 GB text and thousands to tens of thousands of pages, SQL GROUP BY facets are fast enough, and tantivy adds a second store to keep consistent. Switch to tantivy if facet counts over >1M docs or multi-field relevance tuning beyond BM25 weights becomes a need.

## 8. Numbers that justify it
- FTS5 index ~45% of text at full detail, 18% at detail=none [S] -> ~0.1-0.5 GB [E].
- Brute force 100k x 384-d = 68 ms on M1 Pro [S] -> ~0.2-0.5 s on A72 at 150k [E].
- MiniLM int8 ~42 windows/s on Pi 5 [S] -> bge-small int8 ~7-12/s on CM4 [E]; bulk embed is hours, one-time, background.
- Vectors 58-192 MB int8 [E]. RAM total for search < 1 GB with page cache.

## 9. Risks
- No CM4-specific benchmarks found; all CM4 figures are extrapolations. Benchmark first (1-day spike: 5k chunks, both models).
- ort binary supply for aarch64 offline/reproducible builds; fallback is candle (slower).
- FTS5 bm25 k1/b are fixed; no field-length tuning beyond column weights.
- PDF/manual text extraction quality (scans need OCR) will dominate search quality more than the engine choice; not covered here.
- Embedding model changes force re-embedding (hours); key vectors by model id.
- sqlite-vec/usearch/hnsw_rs are all young; pin versions. tantivy aarch64 SIMD path unverified.
- Licences all permissive among recommended parts (MIT, Apache-2.0, public domain); no AGPL found. Verify the final model weights' licences at pin time (bge-small MIT [S]).
