# AI-first ticket server over MCP (Rust): web research, 2026-12-05

## 1. Current MCP spec: 2026-07-28 (the draft changelog is still empty)
Source: https://modelcontextprotocol.io/specification/2026-07-28/changelog , release post https://blog.modelcontextprotocol.io/posts/2026-07-28/ , SEP index https://modelcontextprotocol.io/seps.md

- **Stateless core.** There is no more `initialize` handshake and no `Mcp-Session-Id` header. Every request carries its version and capabilities in `_meta`, and servers MUST implement `server/discover` (SEP-2575). Cross-call state goes in **server-minted handles passed as normal tool arguments** (SEP-2567). Stateless core plus explicit handles fits a ticket DB behind a load balancer.
- **Streamable HTTP** now requires the `Mcp-Method`/`Mcp-Name` headers (SEP-2243). SSE resumability and `Last-Event-ID` are gone: a broken stream loses the request and the client re-issues it with a new ID. **Retries are therefore normal, so write tools need idempotency keys.** stdio is still supported. The old HTTP+SSE transport is Deprecated.
- **Tasks** are now an official extension, `io.modelcontextprotocol/tasks` (SEP-2663, Final). The server decides on each call whether to return `resultType:"task"`. The extension adds `tasks/get` (poll), `tasks/update` (client input) and `tasks/cancel`, and removes `tasks/list`. Claude Code supports MCP tasks from v2.1.304 on 2026-07-28 connections (https://code.claude.com/docs/en/mcp).
- **Elicitation now uses MRTR** (Multi Round-Trip Requests, SEP-2322). The server returns `resultType:"input_required"` with `inputRequests`, and the client retries with `inputResponses`. `requestState` carries correlation. Form and URL modes remain. Claude Code declares both on 2026-07-28 connections.
- **Structured output.** `outputSchema`/`inputSchema` accept any JSON Schema 2020-12 keyword, and `structuredContent` can be any JSON value (SEP-2106). `tools/list` SHOULD come back in a deterministic order, which helps prompt-cache hits. List and read results carry required `ttlMs` and `cacheScope` fields (SEP-2549).
- **Resources and subscriptions.** `resources/subscribe` is replaced by a single `subscriptions/listen` stream. A new **Events extension** (SEP-3415, Final, Oct 2026) delivers events by poll, push or signed webhook, with cursors and an `eventId` for dedup. It suits "ticket changed" feeds. Resource links in tool results have existed since 2025-06-18.
- **Sampling, Roots and Logging are Deprecated** (SEP-2577). Don't build on them; Claude doesn't support sampling anyway.
- **Progress and cancellation:** request-scoped notifications flow on the request's own response stream. Logging is opt-in per request via `_meta`.
- **Tool annotations:** still the four hints `readOnlyHint`, `destructiveHint` (default true), `idempotentHint` and `openWorldHint`. All are untrusted hints that clients use mainly for confirmation prompts. Open drafts: SEP-1913 trust/sensitivity, SEP-1984 governance, SEP-1862 preflight (https://blog.modelcontextprotocol.io/posts/2026-03-16-tool-annotations/).
- **Batching:** JSON-RPC batching was **removed in 2025-06-18** and has not come back.
- **Auth:** OAuth resource-server model with RFC 9207 `iss` checks. DCR is deprecated in favour of Client ID Metadata Documents. Enterprise Managed Auth is an extension.
- **Transactions, preview or dry-run:** **no SEP for these appears in the SEP index.** SEP-1862 (preflight checks) is the closest; its status isn't shown there and it's absent from the index's Final list. Plan to build dry-run and preview as ordinary tool parameters, such as `dry_run:true` returning a diff and a confirm handle.
- Also relevant: the **Skills extension** (SEP-2640) lets a server ship a SKILL.md that teaches Claude how to use its tools. Claude Code supports it, and rmcp has a `skills-fs` feature.

## 2. Rich outputs in Claude
- **MCP Apps** (SEP-1865, Final; launched 2026-01-26, https://blog.modelcontextprotocol.io/posts/2026-01-26-mcp-apps/). A tool links to a `ui://` resource with mime type `text/html;profile=mcp-app`. The HTML renders in a sandboxed iframe inside **claude.ai, Desktop and iOS/mobile (and Cowork)**. The app can call tools itself. For a remote server, set `_meta.ui.domain` = sha256(url)[0:32] + `.claudemcpcontent.com`. Docs: https://claude.com/docs/connectors/building/mcp-apps , troubleshooting: https://claude.com/docs/connectors/building/mcp-apps/troubleshooting.md . **Claude Code does not render MCP Apps.** It only hides UI resources from `@` and the resource list (https://code.claude.com/docs/en/mcp).
- **What Claude's hosted client supports** (https://claude.com/docs/connectors/building/index.md): text and image tool results, and text or binary resources. **Not supported:** resource subscriptions, sampling, "advanced/draft capabilities". Limits: claude.ai and Desktop allow about 150k characters per result and a 240 s timeout. Claude Code allows 25k tokens (`MAX_MCP_OUTPUT_TOKENS`), and text over 50k characters is written to a file unless the tool sets `_meta["anthropic/maxResultSizeChars"]` (max 500k).
- **Images:** In Claude Code the model sees PNG, JPEG, GIF and WebP inline. In claude.ai the model sees them, but they **are not rendered inline in the reply** (open issue https://github.com/anthropics/claude-ai-mcp/issues/238). PDFs, `resource_link` and embedded blobs reportedly get dropped or ignored by the hosted connector; this is a community report, not confirmed by Anthropic.
- **Charts, maps, diagrams and interactive boards → use an MCP App** (the official examples include a chart, map and sheet music: https://github.com/modelcontextprotocol/ext-apps/tree/main/examples). **For Claude Code, return plain text, markdown or Mermaid.** Keep the first payload lean and let the app fetch details through app-only tools.

## 3. "Anthropic HWS"
No product called "HWS" turns up. The closest match is Anthropic's **Model Hardware Standard (MHS)**, an "MCP for hardware" research preview announced 2026-08-27 (https://anthropic.com/news/model-hardware-standard-research-preview). It's a driver layer with read/write primitives and natural-language device tags compiled into a reference file. Safety limits are enforced in the driver, below the model, and agents reach it via MCP, CLI or code. There's **no public spec, SDK or GitHub repo yet**: access is by application at modelhardwarestandard.com, and open-sourcing is planned later (https://levelup.gitconnected.com/anthropic-just-quietly-shipped-mcp-for-robots-and-the-spec-is-a-google-form-e5330c9361f1). Joshua most likely means MHS.

## 4. Rust SDKs
- **rmcp** (official, https://github.com/modelcontextprotocol/rust-sdk): v3.12.1 (2026-12-02), 3.0 shipped July 2026. **Promoted to Tier 1 on 2026-08-21** with 67/67 server and 50/50 client conformance (https://www.digitalapplied.com/blog/mcp-sdk-conformance-tiers-what-tier-1-means).
  - Spec support: targets 2026-07-28 (`server/discover`, cache hints).
  - Features: `task_manager` module for SEP-2663 tasks, `elicitation`, `#[tool]` macros, a `Json<T>` wrapper for structured output, streamable-HTTP server and client, stdio, `auth` plus `auth-enterprise-managed`, `skills-fs`.
  - **No built-in MCP Apps helpers are documented**, so `ui://` resources and `_meta` have to be hand-built.
  - Docs coverage is about 50%.
  - Turn off the default `chrono` feature (RUSTSEC-2026-0543).
  - Sources: https://docs.rs/crate/rmcp/3.12.0 , https://docs.rs/rmcp/latest/rmcp/
- **tower-mcp** (https://docs.rs/crate/tower-mcp/0.17.2; latest 0.30.3, 2026-12-04): built on tower, fully documented, with `mcp-apps` and tasks features and 2026-07-28 behind a feature flag (default is 2025-11-25). It's still 0.x.
- Others: `rust-mcp-sdk`, `pmcp`, `fastmcp-rust`, `mcpkit`.
- **Recommendation: rmcp**, the Tier 1 official SDK. Use tower-mcp's Apps code as a reference.

## 5. Token efficiency and concurrent writers
Anthropic posts: https://anthropic.com/engineering/writing-tools-for-agents , https://anthropic.com/engineering/advanced-tool-use , https://www.anthropic.com/engineering/code-execution-with-mcp

- **Keep the tool count small and consolidate.** Build workflow-level tools (one "schedule" tool instead of separate list and create tools). Namespace them (`tickets_search`, `tickets_update`).
- **Tool search** (`defer_loading`): 77K → 8.7K tokens, an 85% cut, and Opus 4.5 accuracy went from 79.5% to 88.1%. Claude Code turns it on by default. Use `alwaysLoad` for the few tools Claude needs on every turn.
- **Programmatic tool calling / code mode:** 37% fewer tokens; the code-execution post shows 150k → 2k tokens. Make results scriptable so intermediate data never enters context.
- **`input_examples`:** 72% → 90% accuracy on complex parameters.
- **`response_format` concise/detailed:** 72 vs 206 tokens in the Slack example.
- **Pagination, filters and truncation** with defaults, and truncation messages that tell the agent how to narrow its search.
- **Names over UUIDs.** Readable names reduce hallucination. Use short readable handles such as `T-123`.
- **Errors that teach:** say what to fix and show a valid example. Claude Code keeps only the first and last 5k characters of error text over about 11k characters.
- **Concurrent writers** (https://dev.to/odrin/why-ai-coding-agents-need-work-attempts-leases-and-checkpoints-53k4, plus standard practice):
  - Claims are **leases** with expiry and a heartbeat. "In progress" is derived from a live lease, not stored.
  - Use **fencing tokens or generation numbers** so a stale worker's writes are rejected.
  - Use **optimistic concurrency**: an `expected_version`/etag on every update, and on conflict return the current state plus the diff, so Claude can retry in one step.
  - Use **idempotency keys** on every write: the same key returns the same result, and reuse with a different body is rejected. This is required by the 2026-07-28 rule to re-issue on a dropped stream.
  - Use checkpoints so a new attempt resumes from the last summary.
  - Set `idempotentHint` and `destructiveHint` honestly.
