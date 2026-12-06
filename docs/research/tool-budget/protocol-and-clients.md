# Tool budget research: MCP protocol, client loading, Anthropic guidance

Date: 2026-12-05. Scope: research only, no code changed.
Question: how many tools should the FlynnOS MCP server expose, how big may `tools/list` be, how should we measure it, and which loading mechanism should we rely on, given Claude (Claude Code, claude.ai / Claude desktop, Agent SDK) is the main client.

**Marking.** Every claim carries one tag:
- **[checked]** read at the cited source URL during this research (2026-12-05; a few pages were served from a fetch cache dated 2026-10 to 2026-12, noted where so).
- **[memory]** from the agent's own knowledge or arithmetic, not confirmed at a source. Treat as a hypothesis to verify.

---

## 0. Answer in one screen

1. **Count tokens, not bytes.** Claude bills and budgets tool definitions as input tokens, and tokenizers differ by model (Claude 4.7+ produce ~30% more tokens for the same text). Bytes are only a cheap proxy. [checked, sections 3.1 and 3.2]
2. **Claude Code, the Agent SDK and claude.ai already defer MCP tools by default.** In Claude Code only tool *names* and *server instructions* reach the context at session start; full definitions load on demand through tool search (up to 5 per search). So for Claude, the number that costs context on every turn is not the whole `tools/list` but: names + server instructions + any tools we mark `anthropic/alwaysLoad`. [checked, section 2.1]
3. **Accuracy, not just tokens, sets the tool-count ceiling.** Anthropic says selection degrades past 30 to 50 loaded tools; OpenAI says keep a namespace under 10 functions; GitHub cut VS Code's default toolset 40 to 13 and gained 2 to 5 points. [checked, sections 2 and 3]
4. **Recommended budget (section 5):** keep a token-based CI test with three numbers: (a) the always-loaded core (names + instructions + `alwaysLoad` tools) at or under ~3,000 tokens; (b) each tool at or under ~600 tokens and its description under the 4,096-char Claude Code cut; (c) the whole catalog as a soft warning at ~15,000 tokens (well under the 10%-of-context `auto` threshold). Keep the byte test as a fast guard, but derive its number from the token budget.
5. **Loading mechanism:** rely on the client's own tool search (Claude's `defer_loading` / Claude Code tool search), helped by: excellent server `instructions`, searchable names and front-loaded descriptions, `anthropic/alwaysLoad: true` on 3 to 5 core tools (`brief`, `find`, `get`, maybe `apply`), deterministic order, and `listChanged` for plugins. Do **not** build our own lazy-loading meta-tool now; the MCP spec has no standard for it yet (only a working group). [checked + recommendation]

---

## 1. The MCP protocol (2025-11-25 and 2026-07-28)

Sources: 2025-11-25 tools page https://modelcontextprotocol.io/specification/2025-11-25/server/tools ; 2026-07-28 tools page https://modelcontextprotocol.io/specification/2026-07-28/server/tools ; 2026-07-28 changelog https://modelcontextprotocol.io/specification/2026-07-28/changelog ; 2026-07-28 schema https://modelcontextprotocol.io/specification/2026-07-28/schema ; release post https://blog.modelcontextprotocol.io/posts/2026-07-28/

### 1.1 `tools/list` and pagination
- `tools/list` supports pagination with an opaque `cursor` in the request and `nextCursor` in the result, in both 2025-11-25 and 2026-07-28. [checked, both tools pages]
- `nextCursor`: "An opaque token representing the pagination position after the last returned result. If present, there may be more results available." [checked, schema]
- Page size is the server's choice and clients must not assume a fixed size. [memory: from the pagination utility page; the 2026-07-28 pagination page failed to load during this research]
- **Pagination does not reduce model context.** Clients fetch all pages and then decide what to put in front of the model. Pagination is a transport/size tool, not a lazy-loading tool. [memory: inference; no client doc found that loads only page 1 into context]

### 1.2 New in 2026-07-28 that matters for tool lists
- Protocol-level sessions removed; "List endpoints (`tools/list`, `resources/list`, `prompts/list`) no longer vary per-connection." [checked, changelog]
- The tool set "MUST NOT vary per-connection or as a side effect of other requests on the connection" but "MAY vary by the authorization presented on the request". [checked, 2026-07-28 tools page]
  - **Consequence for FlynnOS:** a pattern like "call `enable_plugin` and the tool list grows" (session-scoped dynamic registration) is **not allowed** under 2026-07-28. Tool lists may change over time globally (config, installed plugins) with a `list_changed` notification, or per credential, but not per connection. [checked rule + memory inference]
- Servers "SHOULD return tools in a deterministic order ... Deterministic ordering enables clients to reliably cache the tool list and improves LLM prompt cache hit rates". [checked, tools page and changelog minor change 3]
- `tools/list` results now must carry `ttlMs` (freshness hint, like HTTP max-age) and `cacheScope` (`public` / `private`). [checked, changelog minor change 5 and schema]
- `list_changed` now flows on a `subscriptions/listen` stream that the client opts into with `toolsListChanged: true`. [checked, changelog major change 4 and tools page]
- `inputSchema` / `outputSchema` may use any JSON Schema 2020-12 keyword, with `$ref` resolution rules. [checked, changelog minor change 10]
- `x-mcp-header` lets a schema property be mirrored into an `Mcp-Param-{name}` HTTP header. Irrelevant to budget except that it adds bytes. [checked, tools page]
- Tasks moved to the `io.modelcontextprotocol/tasks` extension; `execution.taskSupport` on Tool is gone from the core Tool shape in 2026-07-28 (it was in 2025-11-25). [checked: present in 2025-11-25 tool fields, absent in 2026-07-28 Tool interface]
- Roots, Sampling and Logging are deprecated. [checked, changelog]

### 1.3 Tool definition fields
- Tool = `name`, optional `title`, optional `description` (optional in 2026-07-28; in 2025-11-25 it was listed without "Optional"), optional `icons`, required `inputSchema` (`type: "object"` at root), optional `outputSchema`, optional `annotations`, optional `_meta`. [checked, 2026-07-28 schema `Tool` interface]
- Tool names SHOULD be 1 to 128 chars, case-sensitive, only `A-Z a-z 0-9 _ - .`, unique within a server; `admin.tools.list` is a valid example (dots allowed). [checked, both tools pages]
- Clients aggregating servers SHOULD disambiguate collisions, e.g. by prefixing with a server id. [checked, 2026-07-28 tools page]
- `description` "can be thought of like a 'hint' to the model". [checked, schema]

### 1.4 Tool annotations
All are **hints**; "Clients should never make tool use decisions based on `ToolAnnotations` received from untrusted servers." [checked, schema]

| Field | Meaning | Default |
|---|---|---|
| `title` | human-readable title | none |
| `readOnlyHint` | does not modify its environment | false |
| `destructiveHint` | may do destructive updates (only meaningful when not read-only) | true |
| `idempotentHint` | repeat calls with same args have no extra effect (only when not read-only) | false |
| `openWorldHint` | interacts with an open world of external entities | true |

[checked, schema `ToolAnnotations`]
- No annotation exists for "defer", "priority", "group" or "category" in the core spec. [checked: the five fields above are the complete interface]
- Annotations are not part of what Claude's API `tools` array contains (name, description, input_schema), so they are likely not model-context tokens in Claude clients. [memory: inference from the Claude tool format; not confirmed for each client]

### 1.5 `_meta`
- `Tool._meta` is a free `MetaObject`; vendors put client-specific keys there. Known Anthropic keys (Claude Code): `anthropic/alwaysLoad`, `anthropic/maxResultSizeChars`, `anthropic/requiresUserInteraction`; MCP Apps uses `_meta.ui.visibility`. [checked, https://code.claude.com/docs/en/mcp]
- In 2026-07-28, protocol version, client info and client capabilities travel in each request's `_meta` under `io.modelcontextprotocol/*` keys. [checked, changelog major change 2]

### 1.6 Deferred / lazy loading, groups, namespaces in the spec
- **Not in the core spec.** No deferred-loading field, no tool groups, no namespaces beyond the dot in names. [checked: absent from both tools pages and the schema]
- The **Progressive Disclosure Working Group** (renamed from Primitive Grouping, became a WG on 2026-09-21) explores grouping, tool-search and code-mode as *reference extensions*; status "Active Exploration"; deliverable on the table is a "MCP Grouping Convention v0.1" (Proposed, a pattern, not spec). It "does not have authority to approve protocol changes". [checked, https://modelcontextprotocol.io/community/working-groups/progressive-disclosure]
  - **Consequence:** nothing standard to build to yet. Watch it; don't invent a bespoke grouping protocol. [recommendation]

### 1.7 Resources, prompts, skills (alternatives to more tools)
- Resources and prompts are separate primitives with their own `*/list`, both paginated and (2026-07-28) cacheable. [checked, changelog minor change 5]
- Tools are "model-controlled" (model discovers and invokes them). [checked, tools pages] Resources are application-controlled and prompts user-controlled. [memory: from the resources/prompts pages, not re-fetched]
- **Skills over MCP** (`io.modelcontextprotocol/skills`, SEP-2640 Final): a server exposes `SKILL.md` workflows via `skills/list`, `skills/get`, `resources/read`; clients load instructions "only when needed"; hosts "MUST NOT retrieve files ahead of need". [checked, https://modelcontextprotocol.io/extensions/skills/overview.md]
- Client support for Skills over MCP: the community matrix shows only ChatGPT "Partial" among hosts; Claude (web), Claude Desktop and Claude Code show no support mark. [checked, https://modelcontextprotocol.io/extensions/client-matrix.md ; matrix is community-maintained and may lag]
  - **Consequence:** good future home for "how to use FlynnOS" guidance that today bloats descriptions, but not usable with Claude yet. Use server `instructions` now. [recommendation]

---

## 2. How clients actually load tools

### 2.1 Claude Code (CLI, also the engine of the Agent SDK)
Source: https://code.claude.com/docs/en/mcp (sections "Scale with MCP tool search", "Configure tool search", "MCP output limits and warnings")
- "Tool search is enabled by default: MCP tools are deferred and discovered on demand." [checked]
- "Only tool names and server instructions load at session start ... Claude Code doesn't impose a fixed per-server tool cap; the practical limit is your context window budget." [checked]
- `ENABLE_TOOL_SEARCH`: unset/`true` = all MCP tools deferred; `auto` = load upfront until deferrable definitions total 10% of the context window, then search; `auto:N` = custom %; `false` = everything upfront. [checked]
- Fallback to upfront loading on older models, Azure-hosted Foundry, HIPAA sessions, `CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS`, and gateways that reject `defer_loading`. [checked]
- **Description cuts:** server instructions, and descriptions of tools that load upfront, are cut at **4,096 characters**; descriptions of tools loaded through tool search at **16,384**. Tool search matches only within the shorter limit, so "put the words Claude would search for near the start". Before v2.1.296 the upfront limit was 2,048. Override: `CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH`. [checked]
- **Per-tool control:** `_meta["anthropic/alwaysLoad"]: true` makes one tool load upfront; the user's server config `alwaysLoad` can override it either way. Docs: use upfront loading "for a small number of tools that Claude needs on every turn". [checked]
- Server instructions guidance for authors: say what category of tasks the tools handle, when Claude should search for them, key capabilities. [checked]
- `list_changed`: interactive sessions refetch tools/prompts/resources; `-p` mode and Agent SDK refetch the tool list only. [checked]
- Output limits (relevant to response design, not `tools/list`): warning at 10,000 tokens per tool output, default max 25,000 (`MAX_MCP_OUTPUT_TOKENS`), text results over 50,000 chars saved to a file unless `anthropic/maxResultSizeChars` (ceiling 500,000); error text over ~11,000 chars keeps first and last 5,000. [checked]

### 2.2 Claude Agent SDK
Source: https://code.claude.com/docs/en/agent-sdk/tool-search.md
- Tool search on by default; same `ENABLE_TOOL_SEARCH` values; `auto` counts every deferrable definition (all non-`alwaysLoad` MCP tools from all servers plus on-demand built-ins) against one combined threshold. [checked]
- "50 tools can use 10-20K tokens"; "Tool selection accuracy degrades with more than 30-50 tools loaded at once." [checked]
- Up to 5 tools loaded per search; loaded tools persist until compaction; "With fewer than ~10 tools whose definitions fit comfortably in the context window, loading everything upfront is typically faster." [checked]
- Discoverability: specific names (`search_slack_messages` beats `query_slack`) and keyword-rich descriptions match more queries. [checked]
- Limits: 10,000 tools in catalog. [checked]

### 2.3 Claude API (Messages) tool search and `defer_loading`
Source: https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool
- `defer_loading: true` "controls what enters the context window, not what you send" (full definitions still sent each request). At least one tool must be non-deferred. [checked]
- Variants: regex (`tool_search_tool_regex_20251119`) and BM25 (`tool_search_tool_bm25_20251119`); both search names, descriptions, argument names and argument descriptions. 5 results by default; up to 10,000 deferred tools. [checked]
- "Claude's ability to pick the right tool degrades once you exceed 30–50 available tools." [checked]
- For MCP via the API's MCP connector: set `defer_loading` on the `mcp_toolset` `default_config` or per tool in `configs`. [checked]
- A deferred tool can't carry `cache_control`; put the cache breakpoint on a non-deferred tool. [checked]
- "Keep your 3–5 most frequently used tools non-deferred". Use tool search with 10+ tools, >10k tokens of definitions, or a growing library; standard calling is better below 10 tools. [checked]

### 2.4 claude.ai web, Claude Desktop, mobile (connectors)
Source: https://support.claude.com/en/articles/13730515-manage-claude-s-tool-access.md
- Per-conversation "Tool access" modes: **Auto (default)** "Claude decides dynamically which connectors to load"; **Always available** loads all connectors upfront (recommended for <10 connectors used constantly); **On demand** loads nothing until Claude searches (10+ connectors). Guidance: <10 connectors Always, 10 to 30 Auto, 30+ On demand or Auto. [checked]
- Unit is the **connector** (server), not the tool; the article mentions per-connector access settings only briefly. Whether claude.ai honors `anthropic/alwaysLoad` per tool is **not documented** there. [checked absence; per-tool behavior unknown]

### 2.5 OpenAI / ChatGPT
- Responses API `tool_search` + `defer_loading`; recommends namespaces or MCP servers over loose functions ("models have primarily been trained to search those surfaces"); initially the model sees only namespace/server name and description; keep each namespace to "fewer than 10 functions"; loaded tools are appended at the end of context to preserve cache; only `gpt-5.4` and later support it; in the Agents API MCP tools are deferred automatically. [checked, https://developers.openai.com/api/docs/guides/tools-tool-search]
- ChatGPT custom MCP servers: write actions need confirmation by default; it respects `readOnlyHint` and treats tools without it as writes; SSE and streaming HTTP; users can refresh to pull new tools, descriptions and server instructions. No tool count limit stated. [checked, https://developers.openai.com/api/docs/guides/developer-mode]
  - **Consequence:** our `readOnlyHint` must be accurate; it changes UX in ChatGPT. [recommendation]

### 2.6 Cursor
- Historic hard 40-tool cap in Cursor's IDE (many 2025 forum threads). [memory; thread titles seen in search: https://forum.cursor.com/t/tools-limited-to-40-total/67976 , not opened]
- Jan 6, 2026: "dynamic context discovery" syncs MCP tool descriptions to a folder; the agent gets only tool names statically and looks tools up on demand; A/B test "reduced total agent tokens by 46.9%" in runs that called an MCP tool. [checked, https://cursor.com/blog/dynamic-context-discovery]
- Cursor CLI: July 2026 staff said the cap was "a per-model provider cap on the number of tools" and progressive loading wasn't supported; Sept 9, 2026 staff said "the CLI now loads MCP tool definitions only when needed". [checked, https://forum.cursor.com/t/cli-mcp-tool-limits/165642]

### 2.7 VS Code / GitHub Copilot
- Local harness error "Cannot have more than 128 tools per request"; fix is deselecting tools/servers. Experimental `github.copilot.chat.virtualTools.threshold` "controls when to group tools for on-demand discovery" (0 disables). [checked, https://code.visualstudio.com/docs/agents/run/tools] The default threshold value was not on the page. [checked absence]
- GitHub: default built-in toolset cut "from the default 40 built-in tools down to 13 core ones"; +2 to 5 points on SWE-Lancer / SWE-bench Verified; ~400 ms lower latency; embedding-based tool selection 94.5% coverage vs 69.0% static list. [checked, https://github.blog/ai-and-ml/github-copilot/how-were-making-github-copilot-smarter-with-fewer-tools/]

### 2.8 Gemini CLI
- `includeTools` / `excludeTools` per server; names become `mcp_{serverName}_{toolName}`, truncated past 63 chars; strips `$schema` and `additionalProperties`; resources via `@server://...`, prompts as slash commands. No tool count limit, lazy loading or `list_changed` handling documented. [checked, https://raw.githubusercontent.com/google-gemini/gemini-cli/main/docs/tools/mcp-server.md ; cached copy dated 2026-11-19]
  - **Consequence:** keep FlynnOS names short: server alias + tool name must stay under 63 chars. Dotted names (`logs.tail`) are spec-valid but may be sanitized by some clients. Prefer `snake_case` (`logs_tail`). [checked limit + memory inference about sanitization]
- Google Antigravity IDE reportedly has a hardcoded 100-tool limit. [memory: only a forum thread title seen in search, not opened]

---

## 3. Anthropic guidance and numbers

### 3.1 Cost model
- Tool definitions (names, descriptions, schemas) are input tokens and are priced as such; plus a fixed tool-use system prompt (e.g. 286 tokens for Opus/Sonnet/Haiku 5.5 with `auto`, 406 with `any`/`tool`). [checked, https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview]
- `count_tokens` accepts client tools, is free (separate RPM limits), returns an estimate; it rejects the MCP connector and server tools like tool search. [checked, https://platform.claude.com/docs/en/build-with-claude/token-counting]
- "Claude 4.7 and later models ... use a newer tokenizer. The same input text produces approximately 30 percent more tokens"; recount per model. [checked, same page]
  - **Consequence:** a byte limit silently means different token limits on different models. [inference]

### 3.2 Published numbers
- Five-server setup (58 tools) ~55K tokens; GitHub ~26K for 35 tools (~740 tokens/tool), Slack ~21K for 11 tools; Jira ~17K; worst seen 134K. [checked, https://www.anthropic.com/engineering/advanced-tool-use]
- Tool search: upfront ~500 tokens, 85% reduction; MCP-eval accuracy Opus 4 49% to 74%, Opus 4.5 79.5% to 88.1%. [checked, same]
- Programmatic tool calling: 43,588 to 27,297 tokens (37% less) on complex research; accuracy gains 25.6 to 28.5 and 46.5 to 51.2. [checked, same]
- Tool use examples: 72% to 90% on complex parameter handling. [checked, same] Note these are an API-level `input_examples` field; MCP has no field for them, so in MCP they'd go into the description. [memory]
- "Keep your three to five most-used tools always loaded, defer the rest." [checked, same]
- Agent SDK: "50 tools can use 10-20K tokens" (200 to 400 tokens/tool). [checked, section 2.2]

### 3.3 Design guidance
- "More tools don't always lead to better outcomes"; consolidate multi-step operations into single tools; namespace by service and resource (prefix vs suffix matters, test it); return high-signal, human-readable context; offer `response_format` concise/detailed; paginate/filter/truncate with sensible defaults (Claude Code caps responses at 25,000 tokens by default); write descriptions as for a new hire; unambiguous param names; evaluate with realistic tasks. [checked, https://www.anthropic.com/engineering/writing-tools-for-agents]
- "Bloated tool sets" are a common failure; curate a "minimal viable set"; "If a human engineer can't definitively say which tool should be used in a given situation, an AI agent can't be expected to do better"; prefer just-in-time context via lightweight identifiers. [checked, https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents]

---

## 4. What this means for FlynnOS today

- Current CI test (`crates/flynnos-mcp/tests/tools.rs`, line ~145) sums `serde_json::to_string(&d.to_tool()).len()` over the catalog and asserts `< 16_000` bytes. It counts per-tool JSON only; it excludes server `instructions`, the JSON-RPC envelope and `ttlMs`/`cacheScope`. [checked locally in /home/claude/flynnos-main]
- Rough conversion: compact JSON schemas run ~3 to 4 bytes per token on pre-4.7 tokenizers, so 16,000 bytes ~4,000 to 5,500 tokens, ~30% more on 4.7+ tokenizers (~5,200 to 7,000). [memory for bytes/token ratio; tokenizer uplift checked]
- At 9 tools that's up to ~1,800 bytes per tool; at 30 tools the same 16 KB cap would force ~530 bytes per tool, which is too tight for good descriptions. So the arbitrary byte cap will start forcing worse descriptions exactly when the tool count grows. [arithmetic]
- In Claude Code / Agent SDK with default tool search, the full catalog is not loaded upfront, so total size mostly matters for: (a) users or clients that load upfront (`ENABLE_TOOL_SEARCH=false`, gateways, Foundry, Cursor/VS Code older paths, Gemini CLI), and (b) the `auto` 10% threshold. Per-turn cost for Claude is names + instructions + `alwaysLoad` tools + whatever got searched. [checked mechanism + inference]

## 5. Recommendations for FlynnOS

**R-A. Measure in tokens; keep bytes only as a derived guard.**
- Build a small budget tool (dev-only, not runtime) that renders each tool exactly as Claude sees it (`name`, `description`, `input_schema`; annotations and `_meta` excluded) and counts tokens with the Anthropic `count_tokens` endpoint on the current default model, minus a no-tools baseline. Commit the result as a checked-in snapshot (`docs/tool-budget.json` or similar) so CI stays offline and free (public repos, free Actions, no API key in CI). [recommendation; endpoint facts checked]
- CI then checks bytes against the snapshot ratio, and fails if the snapshot is stale (hash of the rendered catalog differs). Re-run counting locally when tools change. [recommendation]

**R-B. Count three things, with these limits (proposed, for Joshua to approve as a rules/CI change):**
1. **Always-on core** = server `instructions` + all tool names + full definitions of `anthropic/alwaysLoad` tools: target <= 3,000 tokens. This is what every Claude Code turn pays. [recommendation; based on "3 to 5 always loaded" and ~500-token search overhead, checked]
2. **Per tool**: <= 600 tokens each, description <= 4,096 chars with search keywords in the first ~300 chars (the 4,096 cut applies to upfront tools; matching uses only the shorter limit). Server instructions <= 4,096 chars hard. [recommendation; limits checked]
3. **Whole catalog**: soft warn at 15,000 tokens, hard fail at 25,000. Rationale: under 10% of a 200K context (20K) keeps `auto` mode from flipping in small-context setups, and stays comfortable for clients that load everything upfront. [recommendation; 10% rule checked; context sizes memory]
- **Count limit**: aim for <= 20 core tools in the always-shipped server; never more than ~30 total exposed at once (selection degrades past 30 to 50). Put plugin tools (lists, calendar, notes, knowledge, connectors, SSH) behind config so a user only exposes the plugins they enabled, and keep each plugin family <= ~8 tools (OpenAI's <10 per namespace). [recommendation; thresholds checked]

**R-C. Loading mechanism to rely on: the client's tool search.**
- Don't build a custom "list_tools / enable_group" meta-tool: 2026-07-28 forbids per-connection tool sets, the spec has no grouping standard yet, and Claude/OpenAI/Cursor all now do client-side deferral. [checked facts + recommendation]
- Do: mark 3 to 5 core tools `_meta["anthropic/alwaysLoad"]: true` (suggest `brief`, `find`, `get`, plus `apply` or `capture` once it exists). [recommendation; mechanism checked]
- Do: write strong server `instructions` (<= 4,096 chars): what FlynnOS is, when to search for its tools, the tool families (tickets, assets, logs, plugins), and the core flow (brief, find, plan, apply). This is the main discovery signal when tools are deferred. [checked guidance]
- Do: name for search. Use a consistent family prefix in snake_case (`ticket_find`, `logs_tail`, `system_status`) or keep the short verbs for the core and prefix only plugin families. Avoid dots for portability. Test prefix vs suffix with evals. [checked guidance + recommendation]
- Do: deterministic tool order, sensible `ttlMs` (e.g. 300,000) and `cacheScope: "private"`, `listChanged: true` with a notification when plugins are enabled/disabled. [checked spec]
- Do: accurate `readOnlyHint` / `destructiveHint` / `idempotentHint`, since ChatGPT and Claude permission UIs use them. [checked]
- Prefer **consolidating** over adding: e.g. one `logs` tool with `mode: tail|summary` rather than two; `show` may fold into `get` with a `format` arg. Each merge saves a name and a description and reduces ambiguity. [checked guidance + recommendation]
- Long "how to" material belongs in server instructions now and in a Skills-over-MCP skill later, when Claude clients support it. [checked status]

**R-D. Evaluate, don't guess.** Add a small eval set of realistic FlynnOS tasks run against Claude Code with tool search on and off, tracking right-tool-first-try rate and tokens per task, before raising any limit. [checked guidance + recommendation]

## 6. Open items / not verified
- Exact default of VS Code `virtualTools.threshold`. [not found]
- Whether claude.ai / Claude Desktop honor per-tool `anthropic/alwaysLoad`. [not documented in the support article]
- Current FlynnOS catalog token count: not measured here (task was no-code). First step of R-A.
- 2026-07-28 pagination page did not load; page-size statements are from memory.

## Sources
- https://modelcontextprotocol.io/specification/2025-11-25/server/tools
- https://modelcontextprotocol.io/specification/2026-07-28/server/tools
- https://modelcontextprotocol.io/specification/2026-07-28/changelog
- https://modelcontextprotocol.io/specification/2026-07-28/schema
- https://blog.modelcontextprotocol.io/posts/2026-07-28/
- https://modelcontextprotocol.io/community/working-groups/progressive-disclosure
- https://modelcontextprotocol.io/extensions/skills/overview.md
- https://modelcontextprotocol.io/extensions/client-matrix.md
- https://code.claude.com/docs/en/mcp
- https://code.claude.com/docs/en/agent-sdk/tool-search.md
- https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool
- https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview
- https://platform.claude.com/docs/en/build-with-claude/token-counting
- https://support.claude.com/en/articles/13730515-manage-claude-s-tool-access.md
- https://www.anthropic.com/engineering/advanced-tool-use
- https://www.anthropic.com/engineering/writing-tools-for-agents
- https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents
- https://developers.openai.com/api/docs/guides/tools-tool-search
- https://developers.openai.com/api/docs/guides/developer-mode
- https://cursor.com/blog/dynamic-context-discovery
- https://forum.cursor.com/t/cli-mcp-tool-limits/165642
- https://code.visualstudio.com/docs/agents/run/tools
- https://github.blog/ai-and-ml/github-copilot/how-were-making-github-copilot-smarter-with-fewer-tools/
- https://raw.githubusercontent.com/google-gemini/gemini-cli/main/docs/tools/mcp-server.md
