# Tool budget research: how the best-regarded MCP servers shape their tool surface

Date: 2026-12-05. Scope: research only, no code changed.
Question: how do the leading MCP servers handle tool count and tool size in 2026, and what should FlynnOS copy for its batch `plan`/`apply` design (today 9 tools: `brief`, `find`, `get`, `history`, `plan`, `apply`, `claim`, `release`, `comment`, growing with plugins)?
Companion file: `protocol-and-clients.md` in this folder covers the MCP spec, client loading (tool search, `alwaysLoad`) and Anthropic's budget guidance. This file covers individual servers and does not repeat that material.

**Marking.** Every claim carries one tag:
- **[checked]** read at the cited source during this research on 2026-12-05. That means a web page, or the server's own source code in a shallow `git clone` made that day (repo and commit date given). Tool counts and average description lengths marked **[checked, counted]** are my own counts from that source. Some web pages came from a fetch cache dated 2026-09 to 2026-12; those are noted.
- **[memory]** from the agent's own knowledge or reasoning, not confirmed at a source. Treat it as a hypothesis.

Description lengths are in **characters of the tool's top-level description only** (not the schema). They are rough: the extraction is a regex over source or README text.

---

## 0. Answer in one screen

1. **Everyone has moved away from one tool per API endpoint.** Notion, Block (Linear), Metabase, Cloudflare and Stripe all say so in writing, and the 1:1 servers are now the deprecated or legacy ones (Notion local server, Stripe local proxy, Cloudflare `?codemode=false`). [checked, sections 2.2, 2.3, 2.6, 2.7, 3]
2. **The best servers have converged on three shapes:**
   - (a) **A few verb tools with a `method`/`action` enum.** GitHub (`issue_read`, `pull_request_read`), Playwright (`browser_tabs`), Metabase (`get_content` plus write tools with `method: create|update`).
   - (b) **Search + execute over a hidden catalog**, with execute split by risk. Cloudflare `search`/`execute`, Stripe `stripe_api_search`/`stripe_api_details`/`stripe_api_read`/`stripe_api_write`, Atlassian `discover`/`executeRead`/`executeWrite`/`executeDestructive`, Zapier `discover_zapier_actions`/`execute_zapier_read_action`/`execute_zapier_write_action`, Composio `COMPOSIO_SEARCH_TOOLS`/`COMPOSIO_MULTI_EXECUTE_TOOL`.
   - (c) **Many small tools, deferred by the client's own tool search.** Sentry since late 2026, Notion's 67 tools, Atlassian's `?tools=all`.

   [checked]
3. **The 2026 trend is to stop building your own lazy-loading inside the server.** GitHub deleted its dynamic-toolsets meta-tools (`enable_toolset` and the others). Sentry switched its own `search_sentry_tools`/`execute_sentry_tool` gateway off by default, because Claude Code, Codex and Cursor now defer tool schemas themselves. Server-side search survives only where the catalog is huge (Cloudflare about 2,600 endpoints, Atlassian 299 tools, Composio 1,500+ toolkits). [checked, sections 2.1, 2.9]
4. **Optional tools are handled with off-by-default groups plus a read-only switch:**
   - GitHub: toolsets, `--tools` and `--read-only`.
   - Playwright: `--caps`.
   - Chrome DevTools: `--category-*` and `--slim`.
   - Supabase: `features` and `read_only`.
   - Sentry: `skills`.
   - Linear: a `/mcp/readonly` endpoint.
   - The filesystem reference server: `--read-only`.

   [checked]
5. **FlynnOS's design already matches the most-praised shape** (few general tools, with a batch of operations applied in one transaction). Section 5 lists what to copy:
   - a dry-run plan that returns a short-lived, signed plan id;
   - risk-tiered apply or risk flags in the plan;
   - plugin operations behind a `describe`-style lookup instead of new tools;
   - toolsets and a read-only mode for plugin extras;
   - 3 to 5 always-loaded tools;
   - capped, handle-based responses.

   [memory: recommendation built on the checked findings]

---

## 1. Comparison table

| Server (source date) | Tools exposed by default | Total available | Avg description (chars) | Shape | Optional / rare tools |
|---|---|---|---|---|---|
| GitHub official (repo, 2026-12-04) | ~44 local default (context, repos, issues, pull_requests, users) [checked, counted] | ~97 local + ~5 remote-only [checked, counted] | ~131 default / ~143 all [checked, counted] | Many specific tools, some consolidated with a `method` enum | Toolsets, `--tools`, `--read-only`, `--lockdown-mode`; dynamic toolsets removed in 2026 |
| Playwright MCP (repo, 2026-12-01) | 25 (24 core + `browser_tabs`) [checked, counted] | 72 [checked, counted] | ~66 all / ~82 core [checked, counted] | Many small action tools | `--caps=vision,pdf,devtools,network,storage,testing,config`; the README now steers coding agents to CLI + skills |
| Chrome DevTools MCP (repo, 2026-12-03) | ~47 (7 categories on by default) [checked, counted] | 63 [checked, counted] | ~181 [checked, counted] | Many small tools ("small, deterministic blocks") | `--category-*` flags, `--slim` (3 tools) |
| Supabase (repo, 2026-12-04) | ~40 (all feature groups except storage) [checked, counted] | ~44 [checked, counted] | ~215 (rough) [checked, counted] | Specific tools plus an `execute_sql` escape hatch | `features=`, `read_only=true`, `project_ref=` (project scoping removes account tools) |
| Sentry (repo, 2026-12-05) | All ~78 to 81 catalog tools (since `EXPOSE_ALL_TOOLS = true`) [checked, counted] | ~81 [checked, counted] | ~242 (median ~245) [checked, counted] | Many task-shaped tools; the old gateway is a fallback | `skills=` / `disable-skills=`, `--experimental` |
| Context7 (repo, 2026-12-06 commit) | 2 (`resolve-library-id`, `query-docs`) [checked] | 2 + about 4 experimental [checked] | Long, fetched from the server per session [checked] | Two-step resolve then query | `--experimental` |
| Filesystem reference (repo, 2026-12-05) | 15 [checked, counted] | 15 | Short to medium [memory] | Specific tools, batched inputs (`read_multiple_files`, `edit_file` with an `edits[]` array and `dryRun`) | `--read-only`, `--read-only-dir` |
| Git reference | ~14 `git_*` tools [checked] | ~14 | short [memory] | 1 tool per git verb | none |
| Memory reference | 9 (`create_entities` ... `open_nodes`), all taking arrays [checked] | 9 | short [memory] | Batch CRUD on a knowledge graph | none |
| Stripe (docs) | 16 named tools [checked] | about 150 API methods behind `stripe_api_read`/`stripe_api_write` [checked] | n/a | Search + details + read/write gateway, plus a few product tools | Agent API key permissions; human confirmation for some actions |
| Cloudflare API (repo + blog) | 4 (`docs`, `search`, `execute`, `whoami`), about 1.1k tokens [checked] | about 2,500 endpoints [checked] | n/a | Code Mode: the model writes JS against the spec and the API | `?codemode=false` gives about 3,000 1:1 tools (about 244k tokens) |
| Atlassian Rovo (README + docs) | 25 "Primary" tools, including `discover`, `executeRead`, `executeWrite`, `executeDestructive` [checked] | 299 [checked, tally by fetch model] | n/a | Primary set + discovery/execute gateway split by risk | `?tools=all`; admin-gated permission groups (`delete_jira`, `manage_jira` off by default) |
| Notion hosted (docs) | 67 listed [checked, cache 2026-10] | 67 (+1 hidden alias) | n/a | Agent-first tools, Markdown content, semantic `search` | Admin-selected subsets for workspace connections |
| Linear (docs) | not published; about 20 to 30 tools [memory] | — | — | One tool per object and verb [memory] | `/mcp/readonly` endpoint, team scoping [checked] |
| Zapier (docs) | 16 static meta-tools in "agentic mode" [checked, cache 2026-10] | thousands of app actions [memory] | n/a | Discover/enable/execute, split read/write | "Managed mode" = 1 tool per chosen action |
| Composio (docs) | 7 meta-tools [checked] | "1,500+ toolkits" [checked] | n/a | Search → manage connection → multi-execute (up to 50 in parallel) | Workbench/bash sandbox for large results |
| Shopify Dev MCP (npm 1.19.3) | about 4 to 6 (`learn_shopify_api`, `search_docs_chunks`, merged `validate`, `validate_theme` ...) [checked, by grep of the package] | same | n/a | Docs, schema and validation tools; validation merged into one tool with an `api` enum | `LIQUID_VALIDATION_MODE` swaps `validate_theme` in or out |

---

## 2. Server by server

### 2.1 GitHub official MCP server
Sources: repo https://github.com/github/github-mcp-server (shallow clone, HEAD 0f01201, 2026-12-04); discussion #1182 https://github.com/github/github-mcp-server/discussions/1182 (cache 2026-10-14); changelog 2025-10-14 https://github.blog/changelog/2025-10-14-github-mcp-server-now-supports-github-projects-and-more/ ; changelog 2025-12-10 https://blog.github.com/changelog/2025-12-10-the-github-mcp-server-adds-support-for-tool-specific-configuration-and-more/ ; PR #2512 https://github.com/github/github-mcp-server/pull/2512

- **Default toolsets came from usage data.** The old "all tools by default" setup caused "excessive context", trouble picking the right tool and higher cost, and "Most users never customize their configuration". Defaults became `context, repos, issues, pull_requests, users`, chosen from usage data plus tools that are used together. Measured effect: **101 → 52 tools, 64.6k → 30.3k tokens** (−53%). No accuracy figures in that post. [checked, #1182]
- **Today:** 23 local toolsets (README table), about 97 local tools plus remote-only extras. The default set is about 44 tools by my count from the README tool lists. [checked, counted]
- **Description size:** average top-level description about 131 chars for default tools and 143 for all. Each tool's snapshot JSON (description + schema + annotations, in `pkg/github/__toolsnaps__`) averages about 3.2 KB. **The schema, not the description, dominates the size.** [checked, counted]
- **Consolidation with `method` enums:**
  - Six PR getters were merged into `pull_request_read` with a `method` argument. `label_write` takes `method: create|update|delete`. The stated reasons: to "reduce tool bloat", and to make "configurations leaner, AI reasoning clearer, and performance faster". [checked, 2025-10-14 changelog]
  - In the current snapshots, `issue_read` has `method ∈ {get, get_comments, get_sub_issues, get_parent, get_labels}`, `issue_write` has `{create, update}`, `pull_request_read` has 9 methods, and `actions_list` has 4. [checked, toolsnaps]
- **Renames are safe.** A deprecation-alias table maps old names to new ones (e.g. `get_issue` → `issue_read`), so configs that name old tools keep working. [checked, docs/tool-renaming.md]
- **Choosing single tools.**
  - The `--tools` flag (and the remote `X-MCP-Tools` header) enables single tools, additive with toolsets.
  - GitHub says loading 3 to 10 of the most-used tools cuts context "by roughly 60-90%" against the default toolsets.
  - Read-only mode takes priority: write tools are skipped even if named in `--tools`.

  [checked, README + 2025-12-10 changelog]
- **Lockdown mode** filters content from users without push access in public repos, as a prompt-injection measure. GitHub says it is "not an authorization boundary". [checked, README]
- **Dynamic toolset discovery is gone.**
  - It worked through the `--dynamic-toolsets` flag and three meta-tools: `enable_toolset`, `list_available_toolsets`, `get_toolset_tools`.
  - PR #2512 removed it as "tech debt cleanup". Its reasons: "Dynamic mode was local-only — never offered by the remote server", and it needed a parallel registration path.
  - The current source has no dynamic-toolset code (grep came back empty).
  - The companion file notes that the 2026-07-28 MCP spec forbids tool lists that change per connection, which this pattern relied on.

  [checked, PR page + repo grep; merge date 2026-05-20 seen only on a mirror page, so marked memory-level for the date]
- **Skills.** The server now bundles workflow "skills" (`--features=skills`) that replace server instructions and are filtered to the enabled tools. [checked, README]

### 2.2 Cloudflare (Code Mode)
Sources: https://blog.cloudflare.com/code-mode/ ; https://blog.cloudflare.com/code-mode-mcp/ ; repo https://github.com/cloudflare/mcp (clone 2026-12-05)

- **Argument:** "LLMs have seen a lot of code. They have not seen a lot of 'tool calls'", so "LLMs are better at writing code to call MCP, than at calling MCP directly". Chained calls keep intermediate results in the sandbox. No benchmark numbers are given for this claim. [checked, code-mode blog]
- **The API server exposes `search` and `execute`, each taking one `code` string.**
  - `search` runs JS against the full OpenAPI spec held on the server.
  - `execute` runs JS that calls `cloudflare.request()` in a V8 isolate, with outbound fetch off by default.
  - The repo also lists `docs` and `whoami`.

  [checked, blog + README]
- **Token comparison from the README:**

  | Approach | Tools | Tokens |
  |---|---|---|
  | Full schemas | 2,594 | 1,170,523 |
  | Required parameters only | 2,594 | 244,047 |
  | Code mode | 3 | about 1,100 |

  The blog says the server is "over 2,500 endpoints" and uses about 1,000 tokens. [checked]
- **Results are capped at about 6,000 tokens per call**, with JSON-preserving truncation marked `--- TRUNCATED ---`. `truncate: false` returns the full result when it goes to a file and not to the model. [checked, README]
- **`?codemode=false`** registers about 3,000 1:1 tools, for clients that already run code mode themselves. [checked, README]

### 2.3 Stripe
Source: https://docs.stripe.com/mcp (fetched 2026-12-05); repo https://github.com/stripe/ai

- **16 named tools.** The core is `stripe_api_search` (find a method by keyword), `stripe_api_details` (its parameters), `stripe_api_read` (any GET) and `stripe_api_write` (any POST/PATCH/PUT/DELETE), plus a handful of product tools. Stripe says read/write "makes much of the API available through MCP without increasing the context window unnecessarily". About 150 API methods are on the allow-list. [checked]
- **Human confirmation is tied to the action, not the tool.**
  - Some actions (e.g. refunds, Treasury `send_money`) need human confirmation in the Dashboard.
  - "Confirmation depends on the action, not only the tool name", because `stripe_api_write` groups many actions.
  - On approval Stripe gives the agent an approval token, and the agent retries. Approvals expire after 24 hours.

  [checked]
- **The local proxy and the agent toolkit are deprecated** in favour of the hosted server plus skills/plugins. [checked, stripe/ai tools/README.md]

### 2.4 Atlassian Rovo MCP
Sources: repo README https://github.com/atlassian/atlassian-mcp-server (clone 2026-11-30); https://support.atlassian.com/atlassian-rovo-mcp-server/docs/supported-tools/

- **Small primary set, the rest on demand.** "Rather than sending every tool definition to the AI client at connection time", the server "exposes a small set of the most-used tools and lets the client discover the rest on demand". `?tools=all` gives a paginated flat list for gateways. [checked, README]
- **25 Primary tools out of about 299.** The primary set includes `discover` ("Natural-language search over the deferred tool catalog") and **three execute tools split by risk: `executeRead`, `executeWrite`, `executeDestructive`.** [checked, supported-tools page; the 299 is the fetch model's tally]
- **Permission groups by product and intent** (read/write/search/delete/manage). `delete_jira` and `manage_jira` are off by default and need an admin. [checked, README]

### 2.5 Sentry
Sources: repo https://github.com/getsentry/sentry-mcp (clone, commit 2026-12-05): `design/mcp-tools.md`, `docs/mcp/harnesses.md`, `packages/mcp-core/src/tools/{surfaces,exposure}.ts`

- **Sentry moved back to a flat list in 2026.**
  - Sentry ran a gateway surface: about 12 top-level tools plus `search_sentry_tools`/`execute_sentry_tool`, "never more than 25".
  - It now sets `EXPOSE_ALL_TOOLS = true`, because "Tier 1 harnesses now defer MCP tool schemas behind their own tool search ... so our gateway is redundant there".
  - The gateway stays as a temporary fallback and may be removed.

  [checked, exposure.ts, surfaces.ts]
- **Design rules worth copying** [checked, design/mcp-tools.md]:
  - "Each tool definition stays small, because every name, description, and schema costs context in every session that lists it."
  - Descriptions carry the guidance on when to pick a tool. Results "do not steer the agent like a system prompt".
  - Every tool sets read-only, destructive and open-world hints, "none is ever left unset".
  - Server instructions stay under 1,500 characters (Claude Code cuts at 4,096).
  - "Tools are not a raw proxy for the Sentry API. A tool exists for a question or task a user brings."
  - A session lists only the tools it can actually call. Skills, scope and mode decide this before a tool is listed.
- **Harness survey (research date 2026-11-03)** [checked, harnesses.md]:
  - Claude Code, Codex and Cursor defer MCP tools natively. Codex searches locally with BM25 and returns up to 8 matches.
  - OpenCode and Pi use client-side Code Mode.
  - VS Code + Copilot defers only for newer Claude and GPT models.
- **Size:** about 81 catalog tools, average description about 242 chars. [checked, counted]

### 2.6 Notion
Sources: https://developers.notion.com/docs/mcp-supported-tools (cache 2026-10-28); https://www.notion.com/blog/notions-hosted-mcp-server-an-inside-look ; repo https://github.com/makenotion/notion-mcp-server

- **Agent-first tools, not endpoint mirrors.** The open-source server mapped endpoints 1:1, and "the 1:1 API mapping created suboptimal experiences for AI agents". The hosted server uses agent-first tools (`create-pages`, `update-page`). "Markdown provides efficient content density per LLM token." [checked, blog]
- **The hosted server now lists 67 tools** in about 10 groups (search, pages/databases, comments, agent sessions, calendar...). Workspace connections expose an admin-chosen subset. Large pages return `truncated: true` plus block ids to fetch on demand. [checked, docs]
- **The local repo is legacy.** It now says the hosted server is preferred, and calls itself "Basic API-derived tools". [checked, repo README]

### 2.7 Linear (and Block's Linear rebuild)
Sources: https://linear.app/docs/mcp ; https://linear.app/changelog/2026-02-05-linear-mcp-for-product-management ; https://engineering.block.xyz/blog/blocks-playbook-for-designing-mcp-servers

- **Linear's official server:**
  - Read-only endpoint `/mcp/readonly` and team scoping. No tool list on the docs page. [checked]
  - The 2026-02 changelog added initiatives, milestones and project updates, and "reduced token usage through better tool documentation". [checked]
  - The tool list is about 20 to 30 object/verb tools (`list_issues`, `get_issue`, `create_issue`, `update_issue`, `list_comments`, `create_comment`, `list_projects`, ...). [memory]
- **Block's own Linear server, three versions:**
  - v1 had "30+ tools", and a simple question needed 4 to 6 calls.
  - v2 grouped reads (e.g. `get_issue_info` with an `info_category` parameter).
  - v3 is **two tools: `execute_readonly_query` and `execute_mutation_query`**, each taking GraphQL. "What originally took 4+ tool calls is now a single GraphQL call."
  - Their Google Calendar server went the same way: four thin tools became one `query_database` (SQL over DuckDB).
  - Advice: design "top-down from the workflow", and "combine multiple internal API calls into a single high-level tool".

  [checked]

### 2.8 Supabase
Source: repo https://github.com/supabase-community/supabase-mcp (clone 2026-12-04)

- **Groups and modes.**
  - Feature groups: docs, account, database, debugging, development, functions, branching, feedback, notebooks (default) and storage (opt-in).
  - `read_only` drops tools that change data.
  - `project_ref` / `projectScoped` drops `project_id` from schemas and removes account-level tools.

  [checked, README + server.ts]
- **About 44 tools.** The general escape hatch is `execute_sql`; migrations go through `apply_migration`. [checked, counted]
- **Two-step confirmation (plan → confirm).**
  - Cost flow: `get_cost` → `confirm_cost`, which returns a `confirmation_id` (a hash of the cost object), and `create_project` must be given that id.
  - Newer flows use "signed multi-round-trip elicitation". This is an HMAC-signed `requestState` bound to the principal, with a TTL (default 600 s), used for cost, destructive SQL and notebook tools.

  [checked, account-tools.ts, server.ts]

### 2.9 Playwright MCP and Chrome DevTools MCP
Sources: https://github.com/microsoft/playwright-mcp (clone 2026-12-01); https://github.com/ChromeDevTools/chrome-devtools-mcp (clone 2026-12-03)

- **Playwright:**
  - 25 default tools, 72 in total. The extras are opt-in with `--caps=` (vision 6, storage 17, devtools 13, network 4, testing 5, pdf 1, config 1).
  - Tab management is one tool, `browser_tabs`, with `action` = list/new/close/select. There is also a code escape hatch, `browser_run_code_unsafe`.
  - The README now tells coding agents to prefer "CLI + SKILLs ... because CLI invocations are more token-efficient: they avoid loading large tool schemas".

  [checked, counted]
- **Chrome DevTools:**
  - 63 tools in 13 categories. Seven categories are on by default (about 47 tools); six are opt-in.
  - `--slim` gives 3 tools (`navigate`, `evaluate`, `screenshot`).
  - Design principles: "Token-Optimized: Return semantic summaries", "Small, Deterministic Blocks", "Self-Healing Errors", "Progressive Complexity" (simple defaults with optional advanced arguments), and "Reference over Value" (return file paths for heavy assets).
  - Microsoft's 2025 survey counted Playwright at 29 tools, so it has grown about 2.5× while keeping a 25-tool default.

  [checked]

### 2.10 Context7
Source: https://github.com/upstash/context7 (clone, commit dated 2026-12-06 +0300)
- **Two stable tools:** `resolve-library-id` (name + the user's question → library id) and `query-docs` (id + question). Experimental tools (feedback, version migration, source grep/list) sit behind `--experimental`. Tool descriptions come from the server's session data (`session.toolSummaries`), so they can be tuned without a release. [checked]

### 2.11 Reference servers (filesystem, git, memory)
Source: https://github.com/modelcontextprotocol/servers (clone 2026-12-05)
- **Filesystem: 15 tools.** `edit_file` takes an `edits[]` array plus `dryRun`, and "If any edit has no match, no edits are applied". The README says: "Best Practice: Always use dryRun first". `--read-only` registers only tools annotated `readOnlyHint: true`, enforced by the server. [checked]
- **Git:** about 14 `git_*` tools, one per verb. **Memory:** 9 tools that all take arrays (`create_entities`, `add_observations`, `delete_relations` ...). [checked]

### 2.12 Zapier and Composio (tool routers)
Sources: https://docs.zapier.com/mcp/how-tools-work (cache 2026-10-28); https://docs.composio.dev/reference/meta-tools
- **Zapier:**
  - "Agentic mode" (default for new servers) gives "16 static meta-tools across six categories": discover/enable/disable actions, `execute_zapier_read_action` / `execute_zapier_write_action`, connections, skills, feedback.
  - "Managed mode" gives one tool per configured action.

  [checked]
- **Composio:**
  - Seven meta-tools: `COMPOSIO_SEARCH_TOOLS` (returns tools *plus an execution plan*), `COMPOSIO_GET_TOOL_SCHEMAS`, `COMPOSIO_MANAGE_CONNECTIONS`, `COMPOSIO_MULTI_EXECUTE_TOOL` (up to 50 in parallel), `COMPOSIO_PROXY_EXECUTE`, and remote bash/workbench for big results.
  - The reason given: "a small set of meta tools instead of hundreds of raw tool definitions".

  [checked]

### 2.13 Shopify Dev MCP
Source: npm `@shopify/dev-mcp` 1.19.3 (package downloaded and grepped, not run); https://shopify.dev/docs/apps/build/devmcp
- **A small tool set:** `learn_shopify_api` (meant to be called first; [memory] it hands back a conversation id that later calls reuse), `search_docs_chunks`, and validators. The README says validation is a "merged `validate` tool" with an `api` enum, and `validate_theme` is registered only in `full` mode. [checked, package README + bundle strings]

### 2.14 Metabase (bonus: very close to FlynnOS's shape)
Source: https://www.metabase.com/blog/mcp-tool-design-lessons (2026-11-17)
- **31 endpoint-shaped tools were redesigned.** The new set has 24 tools, and 10 of them cover the same ground the 31 did. One `get_content` reads all 11 readable kinds and "accepts a batch of IDs". Nine write tools each take `method: create|update`. [checked]
- **Dashboard edits are a list of operations applied in one transaction**, because full layout JSON is about 15,000 chars. [checked]
- **Query handles.** The model writes a query once and passes a `query_handle` on, because "A wrong name errors loudly; a wrong id that exists resolves to the wrong column silently". [checked]
- **On-demand guidance and fix-naming errors.** Skills of more than 5,000 words load on demand through a `learn` tool. Errors name the fix (e.g. "call `browse_data` with `list_tables`"). No eval numbers are published. [checked]

---

## 3. Published evidence that tool overload hurts

| Source | Finding |
|---|---|
| Anthropic, Tool search docs https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool | "Claude's ability to pick the right tool degrades once you exceed 30–50 available tools." "Keep your 3–5 most frequently used tools non-deferred." Up to 10,000 deferred tools; 5 results per search by default. [checked] |
| Anthropic, Advanced tool use https://www.anthropic.com/engineering/advanced-tool-use | 5 servers / 58 tools ≈ 55K tokens (GitHub 35 tools ≈ 26K); worst case 134K. Tool Search: Opus 4 49%→74%, Opus 4.5 79.5%→88.1%. Programmatic tool calling: −37% tokens. Tool-use examples: 72%→90% on complex parameters. [checked] |
| Anthropic, Writing tools for agents https://www.anthropic.com/engineering/writing-tools-for-agents | "More tools don't always lead to better outcomes." Consolidate (`schedule_event`, `search_logs`, `get_customer_context`); namespace by prefix; `response_format` concise (72 tokens) vs detailed (206); 25,000-token response cap in Claude Code; actionable errors. [checked] |
| Anthropic, Code execution with MCP https://www.anthropic.com/engineering/code-execution-with-mcp | Tools as files + code: 150,000 → 2,000 tokens (−98.7%); suggests a `search_tools` with a detail level; warns that a sandbox adds complexity. [checked] |
| Microsoft Research, Tool-space interference https://microsoft.com/en-us/research/blog/tool-space-interference-in-the-mcp-era-designing-for-agent-compatibility-at-scale | 1,470 servers; most have ≤4 tools; the largest has 256; GitHub 91, Playwright 29 at the time; OpenAI's limit is 128 tools and its advice is "fewer than 20 functions at any one time"; 775 tools have colliding names ("search" on 32 servers); median response 98 tokens, but 16 tools return >128k tokens; Composio reports that flattening parameters improved tool calling by 47%. [checked] |
| RAG-MCP (arXiv 2505.03275) https://arxiv.org/abs/2505.03275 | Retrieval before selection: 43.13% vs 13.62% baseline accuracy; prompt tokens cut by >50%. [checked, abstract] |
| GitHub #1182 | Default toolsets cut 49% of tools and 53% of tokens, for "reduced decision paralysis" (no metrics). [checked] |
| Claude Code MCP docs https://code.claude.com/docs/en/mcp | Tool search on by default; descriptions of upfront tools and server instructions are cut at 4,096 chars, deferred tool descriptions at 16,384; `anthropic/alwaysLoad` per tool; output warning at 10,000 tokens, default cap 25,000 tokens, and text over 50,000 chars spills to a file. Server authors should write instructions saying what tasks the tools handle and when to search for them. [checked] |
| Sentry harnesses.md | Native deferral in Claude Code, Codex and Cursor is the reason to drop a server-side gateway. [checked] |

---

## 4. Cross-cutting patterns

1. **Group tools by task and use a `method`/`action` enum** (GitHub `*_read`/`*_write`, Playwright `browser_tabs`, Metabase, Shopify `validate`). This cuts tool count without hiding anything. The cost is a bigger schema per tool, and approval prompts that can no longer tell the methods apart. [checked examples; tradeoff memory]
2. **Search + describe + execute** (Stripe, Cloudflare, Composio, Atlassian, Zapier). The catalog stays on the server. Execute is almost always **split by risk**:
   - Stripe: read/write.
   - Zapier: read/write.
   - Atlassian: read/write/destructive.

   This lets client approval rules and annotations stay meaningful. [checked]
3. **Two-step write with a token.**
   - Filesystem: `dryRun`.
   - Supabase: `get_cost` → `confirm_cost` id, and HMAC `requestState` with a TTL.
   - Stripe: an approval token after a human confirms, then a retry.
   - Metabase: an operations list in one transaction.

   [checked]
4. **Off-by-default extras + a read-only mode + scoping** (every major server). [checked]
5. **Stop doing server-side lazy loading when the client already defers** (Sentry's reversal, GitHub's removal). Keep a gateway only for catalogs in the hundreds or thousands. [checked]
6. **Response shaping:**
   - Cloudflare: about 6k-token cap with marked truncation.
   - Notion: Markdown, `truncated` + ids.
   - Chrome DevTools: summaries; file paths for heavy data.
   - Anthropic: `response_format`.
   - Metabase: handles instead of re-typed ids.

   [checked]
7. **Small, front-loaded descriptions and short server instructions** (Sentry under 1,500 chars; Claude Code cuts at 4,096). Typical averages in well-regarded servers are about 65 to 250 chars per top-level description. The input schema is the bigger cost (GitHub about 3.2 KB JSON per tool). [checked, counted]

---

## 5. What fits FlynnOS's batch `plan`/`apply` design, and what I would copy

The FlynnOS surface (`brief`, `find`, `get`, `history`, `plan`, `apply`, `claim`, `release`, `comment`) is already the "few general tools" shape that Block, Metabase, Stripe and Cloudflare reached after starting with many tools. Nine tools is far below the 30 to 50 tools where Anthropic says accuracy degrades. The risk is not today's count. It is plugins adding tools one by one. [memory, based on section 3]

**Copy:**

1. **Plugins add operation kinds, not tools.**
   - A plugin registers new operation types (and new object kinds for `find`/`get`) in the vocabulary that `plan` accepts. This is the Stripe/Cloudflare/Composio model: one stable execute surface with a growing catalog behind it.
   - Add a way to look up an operation's schema: Stripe `stripe_api_details`, Composio `COMPOSIO_GET_TOOL_SCHEMAS`, Cloudflare `search`.
   - Prefer a `kind`/mode on `brief` or `get` (e.g. `get` on `op:<name>`) over a 10th tool.
   - Keep the full operation vocabulary **out of** the `plan` description, which is cut at 4,096 chars when loaded upfront. Put it behind that lookup.

   [memory: design applying checked patterns]
2. **`plan` returns a short-lived, signed plan id, and `apply` takes only that id.**
   - Model this on Supabase's `confirm_cost` → `confirmation_id` and its HMAC `requestState` with a 600 s TTL, and on Stripe's approval token.
   - Bind the id to the operations, the actor and the state version it was planned against, so `apply` fails loudly if anything moved. That is Metabase's "errors loudly" principle.
   - `plan` should be a true dry run, like filesystem `dryRun`: it returns a diff, a risk class per operation and any warnings.
   - Apply all-or-nothing, as Metabase does and as filesystem `edit_file` does when any edit fails to match.

   [memory: design applying checked patterns]
3. **Make risk visible to the client.** Atlassian splits `executeRead/Write/Destructive`, and Stripe notes that confirmation "depends on the action, not only the tool name". There are two options:
   - (a) Keep one `apply`, and have `plan` mark destructive operations so a human gate can trigger. This is the Stripe style, and the human gate belongs to the later App Safety work.
   - (b) Add `apply_destructive`, so client permission rules and `destructiveHint` annotations can tell the two apart.

   Either way, set MCP annotations on every tool, as Sentry does: `brief/find/get/history/plan` are read-only; `apply` is destructive (worst case); `claim/release/comment` are writes but not destructive. [checked pattern; choice is a Joshua-level design question]
4. **Optional plugin tools that truly need their own tool go into named toolsets that are off by default**, with a `--tools` allow-list and a `--read-only` mode. Read-only mode would register only `brief`, `find`, `get` and `history` (plus `plan`, since it is a dry run). This copies GitHub, Playwright `--caps`, Chrome `--category-*`, Supabase `features`/`read_only`, and filesystem `--read-only`, where the server enforces the switch. [checked pattern]
5. **Do not build our own `enable_toolset`/`search_tools` gateway now.**
   - Mark 3 to 5 core tools `anthropic/alwaysLoad` (e.g. `brief`, `find`, `get`, `plan`, `apply`) and let Claude's tool search defer the rest. This is the Sentry 2026 position and Anthropic's 3-to-5 guidance.
   - GitHub removed exactly this feature, and the 2026-07-28 spec forbids tool lists that change per connection (see the companion file).
   - Revisit only if the catalog reaches hundreds of tools.

   [checked basis]
6. **Response discipline.**
   - Concise by default, with `response_format`/`detail` (Anthropic).
   - Markdown bodies (Notion).
   - A hard cap of about 5 to 6k tokens with marked truncation and an opt-out for file output (Cloudflare).
   - Handles and ids instead of re-sending large objects (Metabase `query_handle`, Chrome "Reference over Value").
   - Errors that name the next call (Metabase, Chrome "Self-Healing Errors").

   [checked patterns]
7. **Budget numbers to aim for.**
   - About 100 to 250 chars per top-level description.
   - Server instructions under 1,500 chars that say *when* to use FlynnOS.
   - A CI check on tokens per tool and in total (see `protocol-and-clients.md`).
   - Batch inputs everywhere (`get` takes many ids, like Metabase `get_content` and filesystem `read_multiple_files`).

   [checked basis + memory]
8. **Version tool names safely** with a deprecation-alias table like GitHub's (`get_issue` → `issue_read`), so renames never break saved configs. [checked]

**Don't copy:**
- **1:1 endpoint tools.** Notion local, Cloudflare `codemode=false` and Block v1 all show the cost. [checked]
- **Full Code Mode (a JS sandbox).** It needs a secure sandbox and limits, which Anthropic lists as a drawback, and our Rust-first stack has no isolate runtime. A declarative operations list in `plan` already gives the main benefit: many steps in one call, with intermediate results kept out of context. OpenCode and Pi wrap MCP servers in Code Mode on the client side anyway, so clean typed schemas serve them too. [memory, with checked facts]
- **Free-form query strings as the main write path** (Block's raw GraphQL mutation tool). The model must know the whole schema, and a free-form write is hard to plan, diff and gate. A typed operations list is safer for a system that needs dry-run and approval. [memory]

**Open questions to test with evals** [memory]:
- Does a single `apply` with risk flags beat `apply` + `apply_destructive` for Claude's selection and for approval UX?
- How long can `plan`'s schema grow (a union of operation kinds) before calls get malformed? Anthropic's tool-use examples raised accuracy from 72% to 90% on complex parameters, so add `input_examples` or examples in the description for `plan`.
- Should operation lookup live in `brief`, in `get`, or in a dedicated `describe` tool?

---

## 6. Source list
- GitHub MCP: https://github.com/github/github-mcp-server ; https://github.com/github/github-mcp-server/discussions/1182 ; https://github.com/github/github-mcp-server/pull/2512 ; https://github.blog/changelog/2025-10-14-github-mcp-server-now-supports-github-projects-and-more/ ; https://blog.github.com/changelog/2025-12-10-the-github-mcp-server-adds-support-for-tool-specific-configuration-and-more/
- Cloudflare: https://blog.cloudflare.com/code-mode/ ; https://blog.cloudflare.com/code-mode-mcp/ ; https://github.com/cloudflare/mcp
- Stripe: https://docs.stripe.com/mcp ; https://github.com/stripe/ai
- Atlassian: https://github.com/atlassian/atlassian-mcp-server ; https://support.atlassian.com/atlassian-rovo-mcp-server/docs/supported-tools/
- Sentry: https://github.com/getsentry/sentry-mcp (design/mcp-tools.md, docs/mcp/harnesses.md, packages/mcp-core/src/tools/surfaces.ts, exposure.ts)
- Notion: https://developers.notion.com/docs/mcp-supported-tools ; https://www.notion.com/blog/notions-hosted-mcp-server-an-inside-look ; https://github.com/makenotion/notion-mcp-server
- Linear: https://linear.app/docs/mcp ; https://linear.app/changelog/2026-02-05-linear-mcp-for-product-management
- Block: https://engineering.block.xyz/blog/blocks-playbook-for-designing-mcp-servers
- Supabase: https://github.com/supabase-community/supabase-mcp
- Playwright: https://github.com/microsoft/playwright-mcp ; Chrome DevTools: https://github.com/ChromeDevTools/chrome-devtools-mcp
- Context7: https://github.com/upstash/context7
- Reference servers: https://github.com/modelcontextprotocol/servers
- Zapier: https://docs.zapier.com/mcp/how-tools-work ; Composio: https://docs.composio.dev/reference/meta-tools
- Shopify: https://www.npmjs.com/package/@shopify/dev-mcp ; https://shopify.dev/docs/apps/build/devmcp
- Metabase: https://www.metabase.com/blog/mcp-tool-design-lessons
- Anthropic: https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool ; https://www.anthropic.com/engineering/advanced-tool-use ; https://www.anthropic.com/engineering/writing-tools-for-agents ; https://www.anthropic.com/engineering/code-execution-with-mcp ; https://code.claude.com/docs/en/mcp
- Microsoft Research: https://microsoft.com/en-us/research/blog/tool-space-interference-in-the-mcp-era-designing-for-agent-compatibility-at-scale
- RAG-MCP: https://arxiv.org/abs/2505.03275
