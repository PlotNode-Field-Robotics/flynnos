# Knowledge Store research (round 1, 2026-12-06)

Inputs for the Knowledge Store design (Sea epic FT-31) and Cast to screens (FT-36). Research only; the research itself decides nothing. **The direction is decided:** F-034 (what the Knowledge Store is: a knowledge store, not a file server; individually addressable files; claim labels; its own system beside GEM) and F-035 (build order: assets and attachments, then the viewer, then the Knowledge Store). Flynn's wants for the human side are summarized in `docs/design/ui.md` §6e. **The design doc (`docs/design/knowledge-store.md`) is not written yet:** Flynn wants to discuss the design with Claude first, so nothing is built from this folder until then.

- `repo-sweep.md`: what already exists in code and decisions that bear on the KS.
- `search.md`: search stack on the CM4 (FTS5 first, optional embeddings).
- `extraction.md`: text and metadata extraction at ingest, jailed workers, queueing.
- `agent-mcp.md`: how frontier models should drive a large KB over our MCP.
- `cast.md`: showing KB items on TVs, Macs and robot displays.
- `external-ai.md`: Grok, Gemini and ChatGPT review round (summary).
