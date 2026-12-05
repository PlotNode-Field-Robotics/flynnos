# FlynnOS decisions

New list for the `flynnos` repo, started 2026-12-05. Older decisions in the private design repo are history; only those that shape the code carried over here are restated below.

## F-001 (2026-12-05): normal repo and what carries over
- FlynnOS is a normal Rust repo: CI on every PR (format, lint, tests on Linux x86, Linux arm64 and macOS, dependency and license check), merge when green, one review per PR.
- Background testing on free runners never blocks a merge: the virtual ARCADE, mutation testing, proofs, a nightly private-data check, and the Smoke bots.
- Commits are under Joshua's name, in UTC. No private data on GitHub. Free Actions only. Rust first. The GitHub Project is kept current, and every PR is linked to it.
- Carried over from the old code: the DISC ledger (envelope header, hash chain, append, replay, Store trait), DISC's SHA-256, the append-only file store, and TRAIL (upcasters and projections).

## F-002 (2026-12-05): tickets first, AI first
- Stage 1 is tickets plus the MCP link. Claude does about 99% of ticket work, so the MCP interface is the main product.
- Design flow: Joshua's wants arrive in batches, then a research round, then a prototype mockup, then his agreement, then the build.
- Standards to build against: MWS (all writes), MCP 2026-07-28, and, where hardware is driven, Hardware Write Safety 0.1 and Anthropic's Model Hardware Standard.

## F-003 (2026-12-05): one MCP engine with S.A.W.
FlynnOS and S.A.W. share one write-safety MCP engine. The S.A.W. team is asked to split the generic parts into a shared crate; FlynnOS builds its item store and ticket model on top of it.
