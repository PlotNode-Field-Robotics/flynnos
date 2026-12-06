# Tool budget research: how tool count and definition size affect LLM agents

Research date: 2026-12-05. Scope: 2024–2026 papers, benchmarks, lab blogs and vendor docs. No code was written.

**Marking:**
- **[checked]** means the claim was read at the source URL during this session (abstract, HTML paper or doc page).
- **[memory]** means it comes from prior knowledge and was not re-read this session. Verify it before quoting.
- **[judgment]** means it is my inference from the evidence, not a source claim.

Caveats:
- Many headline numbers come from vendor blogs (Anthropic, Cloudflare) or from one-off benchmarks. Treat them as directional.
- Several Anthropic numbers were measured on older models (Opus 4 and 4.5). Current Claude models are stronger, so the absolute gaps are likely smaller.
- Some arXiv pages were read only in part, because the fetch truncated them. Those claims are noted where they appear.

---

## 1. Headline answers

1. **More tools hurts selection accuracy, and the cause is mostly confusion and recall, not raw length.**
   - Every scaling study found here shows a drop as tools are added:
     - RAG-MCP and Toollery (synthetic distractors);
     - MCP-Universe (real servers);
     - Superhuman's 584-tool enterprise router (production).
   - Overlapping, near-duplicate tools and catch-all tools are the main mechanism.
2. **Anthropic's own guidance gives the thresholds:**
   - Claude's selection accuracy "degrades beyond roughly 30–50 available tools".
   - Defer tools once you have 10+ tools or more than 10K tokens of definitions.
   - Keep the 3–5 most-used tools always loaded.
   - OpenAI's soft guideline is fewer than 20 functions at the start of a turn.
3. **Deferred loading (tool search) beats loading everything once you are past roughly 10–20 tools.**
   - Anthropic reported accuracy gains (Opus 4 49%→74%, Opus 4.5 79.5%→88.1%) and an 85% token cut.
   - Independent papers (Toollery, RAG-MCP, Superhuman) agree.
   - Retrieval then becomes the bottleneck: about half of LiveMCPBench failures are retrieval errors. Tool names and descriptions must be written to be found.
4. **Fewer, consolidated tools are recommended by both Anthropic and OpenAI.**
   - Over-broad "catch-all" tools have a measured failure mode: they absorbed 19% of predictions in the Superhuman study.
   - Consolidate by workflow, not into one god-tool.
5. **Code-as-action wins on fan-out, many-step and large-data tasks, and it ties or loses on simple single calls.**
   - Anthropic programmatic tool calling: −37% tokens.
   - Anthropic code execution with MCP: 150K→2K tokens in one example.
   - A local benchmark found a crossover around 16 tools for single-step tasks, and about 120× fewer tokens on 100-item fan-out.
   - CodeAct: up to 20% higher success.
6. **Description quality matters a lot.**
   - 97% of real MCP tool descriptions have "smells".
   - Fixing them gave a median +5.85 pp task success, but steps rose 67% and 16.7% of cases regressed.
   - Tool-use examples took Anthropic's complex-parameter accuracy from 72% to 90%.
7. **Context length itself degrades reasoning, even with perfect retrieval:**
   - −13.9% to −85% in one paper;
   - 11 of 13 models fell below 50% of baseline at 32K in NoLiMa;
   - all 18 models in Chroma's tests lose reliability as input grows.
   - Every always-loaded token has a quality cost, not only a dollar cost.
8. **Prompt caching makes static tool definitions cheap, but it is fragile.** Tools sit at the very start of the cache prefix, and any change to a tool definition invalidates the whole cache.

---

## 2. Tool-count scaling studies

### RAG-MCP (Gan & Sun, May 2025): https://arxiv.org/abs/2505.03275 [checked]

- **Setup:** an "MCP stress test" with one ground-truth MCP among N−1 distractors, drawn from 4,400+ servers. The base model was qwen-max.
- **Accuracy by pool position:** read from a heat map, success is above 90% when the target sits at a position below about 30, mixed at roughly 31–70, and mostly failing beyond about 100. The paper's text is partly garbled, so this pattern comes from the figure description.
- **Retrieval vs. all-in-prompt:**
  - Selection accuracy: retrieval 43.13%, all descriptions in the prompt 13.62%, keyword pre-filter 18.20%.
  - Prompt tokens: 1,084 vs. 2,133.84 (about 49% fewer; the abstract says "over 50%").

### "Less is More" (Paramanayakam et al., Nov 2024, edge devices): https://arxiv.org/abs/2411.15399 [checked]

- **Benchmarks:** BFCL (51 functions) and GeoEngine (46 functions).
- **Method:** the LLM first describes the ideal tools without seeing any. Embedding k-NN then picks the top k=3–5 tools or a tool cluster. If confidence is low or a call errors, all tools are provided.
- **Motivating example:** Llama3.1-8b failed with 46 tools and succeeded with 19.
- **Results:**
  - Success rose on most small models, e.g. BFCL Llama3.1-8b to 44.2%. Mistral-8b showed no gain.
  - Execution time fell by up to 70–80%, and power by up to 40–45%.

### MCP-Universe (Salesforce, Aug 2025): https://arxiv.org/abs/2508.14704 [checked]

- **Scale:** 11 real servers, 6 domains, 231 tasks.
- **Top success rates:** GPT-5 43.72%, Grok-4 33.33%, Claude-4.0-Sonnet 29.44%.
- **Tool-count finding:** connecting 7 servers (94 tools), including unrelated ones, cut Claude-4.0-Sonnet's Location Navigation success from 22.22% to 11.11%.
- **Other findings:** a long-context challenge (tokens grow with every step) and an unknown-tools challenge (misused parameters).

### LiveMCPBench (CAS, Aug 2025): https://arxiv.org/abs/2508.01780 [checked]

- **Scale:** 70 servers, 527 tools, 95 tasks.
- **Agent design:** the agent retrieves k=5 tools via MCP-Zero-style server-plus-tool similarity.
- **Top success rates:** Claude-Sonnet-4 78.95%, Claude-Opus-4 70.53%, GPT-5 52.63%. Most models scored 30–50%.
- **Retrieval errors were about 50% of failures.**
- **Effect of k:** k=1 dropped success to 64.21%, and k=10 gave no gain over k=5.

### MCP-Bench (Accenture, Aug 2025): https://arxiv.org/abs/2508.20453 [checked, abstract only]

- **Scale:** 28 live servers, 250 tools, 20 LLMs.
- **Tasks:** include fuzzy instructions with no tool names, which test tool retrieval.
- **Result:** "persistent challenges". The abstract gives no per-tool-count numbers.

### MCPToolBench++ (Ant Group, Aug 2025): https://arxiv.org/abs/2508.07575 [checked, abstract only]

- **Scale:** 4,000+ servers across 40+ categories.
- The abstract names context-window limits from long tool descriptions as a core problem. Its numbers are in the full paper, which was not read.

### Superhuman, "Scaling Enterprise Agent Routing" (Jun 2026): https://arxiv.org/abs/2606.17519 [checked]

The best real-production evidence found.
- **Setup:** 110 agents, 584 tools.
- **Degradation:**
  - Flat GPT-5.4 routing F1 fell from 58.2% to 42.1% (51→584 tools).
  - The drop was 16–23 pp across models, and Sonnet 4.5 degraded fastest (about −20 pp).
  - The loss is recall-driven: recall fell 55%→37%, precision only 68%→60%.
- **Diagnosis:**
  - Near-duplicate tool families (Gmail/Outlook, Jira/Asana) cause a "confusion gap". Even an oracle shortlist fell from 79.0% to 68.8%.
  - Catch-all agents absorbed 19% of flat predictions.
- **Recovery:**
  - Embedding shortlist (k=20): +10–11 pp on synthetic data, +10–16.5 pp on production data.
  - Tool-level retrieval beats pack-level by 2–4 pp.
  - Hierarchical LLM routing scored 47.9%, platform tool search 50.3%.
  - BM25 alone (32.8%) was worse than flat routing.

### "How Many Tools Should an LLM Agent See?" (Meta, May 2026): https://arxiv.org/abs/2605.24660 [checked, partial]

- **Method:** a chance-corrected Bits-over-Random metric. Each doubling of K costs about 1 bit of selectivity.
- **Downstream, Claude Sonnet 4.6 on BFCL:**
  - Fixed K=5: 73.3% end-to-end.
  - Fixed K=1: 65.0% (100% choice accuracy, but recall-limited).
  - Adaptive K≈2.2: 71.7%.
- **Lesson:** showing about 5 candidates is a good default. Showing 1 is too few.

### Toollery (Huawei, 2026): https://arxiv.org/abs/2609.22218 [checked]

- **BFCL-V4 live:** full library 84.1K tokens and 11.8 s, accuracy 0.770. Top-10 retrieval 2.1K tokens and 1.6 s, accuracy 0.837.
- **BFCL-V4 non-live:** 57.0K tokens, accuracy 0.703 → 1.3K tokens, accuracy 0.830.
- **Caveat:** in a cache-aware replay, the billed-cost difference vs. full-library prompting was *inconclusive*. Caching narrows the cost argument, but not the accuracy or latency argument.

### Other studies

- **MCP-Zero (Jun 2025):** https://arxiv.org/abs/2506.01056 [checked]
  - Hierarchical routing: server first, then tool.
  - 98% token reduction on APIBank.
  - Accurate selection among about 3K tools (2,797 tools, 248.1K tokens).
- **ScaleMCP (May 2025):** https://arxiv.org/abs/2505.06416 [checked]
  - 5,000 servers.
  - Its "Tool Document Weighted Average" embeddings weight name and synthetic questions more heavily. The abstract gives no numbers.
- **Dynamic ReAct (Sep 2025):** https://arxiv.org/abs/2509.20386 [checked]
  - Compares 5 architectures. "Search-and-load" was the best balance, with the LLM typically loading fewer than 5 tools.
  - A fixed tool set "enables caching" but degrades in longer conversations.
  - Retrieval Top-5: 40% (baseline embedding) vs. 60% with LLM-enriched tool context.
- **From REST to MCP (Jul 2025):** https://arxiv.org/abs/2507.16044 [checked]
  - 92.4% of tools in REST-backed servers are bare 1:1 endpoint wrappers.
  - Servers expose a median of 19% of API operations.
  - Grouping cut the median tool count per API by one-third. Agent accuracy was not measured.
- **ToolLLM / ToolBench (ICLR 2024):** https://arxiv.org/abs/2307.16789 [checked]
  - 16,464 RapidAPI APIs in 49 categories.
  - Used a neural API retriever because no prompt can hold them all. This is the origin of "retrieve, then call".
- **Gorilla (2023):** https://arxiv.org/abs/2305.15334 [checked]
  - Retriever-augmented API calling reduces hallucination and adapts to doc changes at test time.
- **Berkeley Function Calling Leaderboard:**
  - https://gorilla.cs.berkeley.edu/leaderboard [checked: exists]
  - https://gorilla.cs.berkeley.edu/blogs/8_berkeley_function_calling_leaderboard.html [checked]
  - BFCL's "multiple" category offers only 2–4 functions, plus a relevance category where the right answer is to call nothing. BFCL itself is *not* a tool-count scaling study. Papers above (Meta, Toollery) pool BFCL's functions to create one.
  - [memory] BFCL v3 added multi-turn tasks, and v4 added agentic web-search and memory tasks.

---

## 3. Tool retrieval, routing and toolsets in production

### Anthropic Tool Search Tool

Sources: https://www.anthropic.com/engineering/advanced-tool-use and https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool [checked]

- **Cost of loading everything:**
  - 58 tools from 5 servers ≈ 55K tokens (GitHub alone 35 tools ≈ 26K). Jira ≈ 17K.
  - Anthropic's internal peak was 134K tokens of tool definitions.
- **With tool search:**
  - About 500 tokens upfront, plus about 3K for 3–5 discovered tools, versus about 72K.
  - 85% token reduction.
  - Accuracy: Opus 4 49%→74%, Opus 4.5 79.5%→88.1% (MCP evals).
- **When to use it:** 10+ tools, more than 10K tokens of definitions, falling selection accuracy, or multi-server setups.
- **When standard calling is better:** fewer than 10 tools, every tool used on every request, or very small definitions. The doc says "under 100 tokens" total, which reads oddly; check before quoting.
- **Keep 3–5 most-used tools non-deferred.** At least one tool must be non-deferred, or the API returns a 400.
- **Variants:**
  - Regex: patterns up to 200 characters.
  - BM25: natural-language queries up to 500 characters.
  - Both search names, descriptions, argument names and argument descriptions.
  - Default is 5 results per search. Up to 10,000 deferred tools are allowed.
- **Accuracy limit:** "Claude's tool selection accuracy degrades beyond roughly 30–50 available tools."
- **Caching:**
  - Deferred tools are excluded from the prefix, so tool search does not break the cache.
  - `defer_loading` and `cache_control` cannot be set on the same tool.

### Claude Code MCP tool search

Source: https://code.claude.com/docs/en/mcp [checked]. This is directly relevant to a server consumed by Claude Code or Cowork.

- **On by default:** MCP tools are deferred. Only tool names and server **instructions** load at session start.
- **`ENABLE_TOOL_SEARCH=auto`:** tools load upfront while their definitions total under 10% of the context window, and are deferred above that.
- **Keeping tools loaded:**
  - A server author can set `_meta["anthropic/alwaysLoad"]: true` on individual tools.
  - The user can set `alwaysLoad` for a whole server, and that setting overrides the author's.
  - Docs: "Use this for a small number of tools that Claude needs on every turn."
- **Description and instruction length limits:**
  - 4,096 characters for server instructions and for upfront tool descriptions.
  - 16,384 characters for descriptions loaded through tool search.
  - Text past the limit is cut. Search matches only the text within the shorter limit, so put search words near the start.
  - Before v2.1.296 the upfront limit was 2,048 characters.
- **Server instructions** should say what kinds of tasks the tools handle, when to search for them, and key capabilities.
- **Output limits:**
  - Warning above 10K tokens per tool output.
  - Default maximum 25K tokens (`MAX_MCP_OUTPUT_TOKENS`). Larger outputs are saved to a file.
  - Text results over 50K characters are also saved to a file, unless the tool sets `anthropic/maxResultSizeChars` (hard ceiling 500K).

### OpenAI function calling guide

Source: https://developers.openai.com/api/docs/guides/function-calling [checked, partial]

- Keep fewer than 20 functions available at the start of a turn (a "soft guideline"). Evaluate different counts yourself.
- Use tool search with **namespaces** (e.g., `crm`, `billing`). Keep the namespace description short, and put the detailed usage in each function's description.
- Combine functions that are always called in sequence.
- Don't make the model fill in arguments your code already knows.
- Function definitions are billed as input tokens.

### GitHub MCP server toolsets

Source: https://github.com/github/github-mcp-server [checked, partial]

- `--toolsets` lets the user enable groups of tools, with a default of 5 groups. `--read-only` mode skips all write tools.
- Stated rationale: enabling only needed toolsets "can help the LLM with tool choice and reduce the context size."
- [memory] It also offers a `--dynamic-toolsets` discovery mode. This was not visible in the part of the page that was read.

### MCP spec

- [memory] Servers can declare `tools.listChanged` and send `notifications/tools/list_changed` to change the tool list mid-session.
- Changing tool definitions mid-session invalidates the prompt cache (see section 7).

---

## 4. Consolidated "meta" tools vs fine-grained tools

- **Anthropic, "Writing effective tools for agents" (Sep 2025):** https://www.anthropic.com/engineering/writing-tools-for-agents [checked]
  - Don't wrap every endpoint. Build a few tools for high-impact workflows, e.g. `schedule_event` instead of list-users, list-events and create-event.
  - Avoid overlapping tools.
  - Namespace by service and resource. Prefix vs. suffix naming had model-dependent effects.
  - Offer a `response_format` concise/detailed option. In their example, concise used about ⅓ of the tokens (72 vs. 206).
  - Make error messages actionable. Claude Code caps tool responses at 25K tokens.
- **Claude docs, "Implement tool use":** https://platform.claude.com/docs/en/agents-and-tools/tool-use/implement-tool-use [checked]
  - Group related operations into one tool with an `action` parameter, e.g. `create_pr`/`review_pr`/`merge_pr` → one tool. "Fewer, more capable tools reduce selection ambiguity."
  - Prefix names with the service (`github_list_prs`). This matters more as the library grows and when tool search is used.
- **Counter-evidence (Superhuman, above):** catch-all agents absorbing specific queries made up 19% of flat-routing predictions.
  - [judgment] A consolidated tool works when its scope is crisp (one resource or workflow, with an `action` enum). It fails when it becomes a vague "do anything" bucket that steals queries from specific tools.
- [judgment] **Trade-off of an `action` parameter:**
  - With an enum, the per-action parameter schema becomes a union, which raises the chance of wrong parameters.
  - Mitigations: `input_examples`, per-action required-field documentation, and server-side validation that returns actionable errors.

---

## 5. Code-as-action vs JSON tool calls

- **CodeAct (Wang et al., ICML 2024):** https://arxiv.org/abs/2402.01030 [checked]
  - Python code as the action space; up to 20% higher success rate across 17 LLMs, on API-Bank and a new benchmark.
  - [memory] The new benchmark is M3ToolEval. The paper also reports up to about 30% fewer actions.
- **Cloudflare Code Mode (Sep 26, 2025):** https://blog.cloudflare.com/code-mode/ [checked]
  - MCP schemas are converted to a TypeScript API. The model writes code that runs in a V8 isolate with no internet access; credentials stay in the host.
  - Rationale: LLMs have seen far more real code than tool-call examples.
  - **No measured numbers** are given. Note that the whole TypeScript API is loaded into context.
- **Anthropic, "Code execution with MCP" (Nov 4, 2025):** https://www.anthropic.com/engineering/code-execution-with-mcp [checked]
  - Tools are presented as files (one file per tool), discovered by progressive disclosure, or found with `search_tools` at a chosen detail level (name only / with description / full schema).
  - One example went from 150K to 2K tokens (−98.7%).
  - Caveat: sandboxing, resource limits and monitoring add operational overhead.
- **Anthropic programmatic tool calling:** https://www.anthropic.com/engineering/advanced-tool-use [checked]
  - Average tokens on complex research tasks 43,588→27,297 (−37%).
  - Accuracy: internal knowledge retrieval 25.6%→28.5%, GIA 46.5%→51.2%.
  - Removes 19+ inference passes from a 20-call workflow.
- **"The Bitter Lesson of Tool Calling" (Aug 2026):** https://arxiv.org/abs/2608.06370 [checked, abstract]
  - Typed Python stubs vs. JSON calling on BFCL v4, 14 models.
  - Programmatic calling matches or beats JSON on 11 of 14 models, and on 13 of 14 under parallel fan-out.
  - Under context rot, JSON degraded 2.3% on average while programmatic calling held stable.
- **Independent local benchmark:** https://towardsdatascience.com/code-mode-vs-tool-calling-benchmarks-find-a-16-tool-crossover/ (repo github.com/vumichien/codemode) [checked]
  - Small open models only (Qwen3-Coder-Next, qwen3:8b and smaller), 5 repetitions per cell, explicitly "not a significance study".
  - Code Mode becomes cheaper than JSON calling at about 16 tools for single-step tasks.
  - 100-item fan-out:
    - tokens 698,242 vs. 5,802 (about 120× less);
    - latency 247.8 s vs. 13.9 s;
    - round trips 102 vs. 5.
  - Success for the capable model:
    - single-step: JSON 1.000 vs. code 0.938;
    - chain: 0.988 vs. 0.950;
    - fan-out: 0.784 vs. 1.000.
  - Weak models (the qwen2.5 family) scored 0 in Code Mode.
- [judgment] **Pattern:** JSON calls are best for single, simple actions. Code is best for loops, fan-out, filtering large results, and chaining many calls. A hybrid wins: keep JSON tools, and add one code or batch path for bulk work. The user's existing "batch" tools are a partial version of this.

---

## 6. Description length, quality and examples

- **"MCP Tool Descriptions Are Smelly" (Feb 2026):** https://arxiv.org/abs/2602.14878 [checked, partial]
  - Scale: 856 tools across 103 servers.
  - 97.1% of descriptions have at least one smell, and 56% have an "Unclear Purpose" smell.
  - Augmenting all description components on MCP-Universe gave a median **+5.85 pp** task success and +15.12% evaluator score.
  - Costs: **+67.46% execution steps**, and regressions in 16.67% of cases.
  - Removing examples did *not* significantly hurt. Shorter targeted descriptions could match the full ones, and no single component combination was best everywhere.
  - Related: "From Docs to Descriptions: Smell-Aware Evaluation of MCP Server Descriptions", https://arxiv.org/abs/2602.18914 (found in search, not read).
- **Anthropic Tool Use Examples:** complex-parameter accuracy 72%→90% in internal testing; 1–5 realistic examples per tool. https://www.anthropic.com/engineering/advanced-tool-use [checked]
  - Claude docs: each example costs about 100 tokens (flat values) or about 200 (nested). Use examples only for complex, nested or format-sensitive inputs. https://platform.claude.com/docs/en/agents-and-tools/tool-use/implement-tool-use [checked]
- **Claude docs on description detail:** "by far the most important factor in tool performance". Aim for at least 3–4 sentences, covering what the tool does, when to use it and when not to, parameter meanings, and caveats. [checked, same page]
- **Anthropic, "Writing effective tools":** small description refinements produced large gains, e.g. Claude Sonnet 3.5's SWE-bench Verified state of the art. Write descriptions as you would for a new hire, and use unambiguous parameter names (`user_id`, not `user`). [checked]
- **OpenAI:** examples "may hurt performance with reasoning models". Test whether a person could use the function given only what the model sees. [checked]
- **Dynamic ReAct:** LLM-enriched tool context raised retrieval Top-5 from 40% to 60%. Description content matters for findability, not just for usage. [checked]
- **ScaleMCP and Toollery:** indexing synthetic user-intent questions per tool improves retrieval (Toollery Recall@10 0.571→0.942 on about 79K capabilities). [checked]
- **Tension:** richer descriptions help selection and correct use, but they cost tokens and can add steps. Short-but-precise descriptions usually capture most of the gain (smells paper). This supports a "short upfront, detailed when loaded" split.

---

## 7. Prompt caching of tool definitions

Source: https://platform.claude.com/docs/en/build-with-claude/prompt-caching [checked]

- **Cache prefix order** is `tools` → `system` → `messages`.
  - Changing any tool definition (names, descriptions, parameters) invalidates the tools, system *and* messages caches, i.e. the whole cache.
  - Changing `tool_choice` invalidates only the messages cache.
- **Minimum cacheable prompt length:**
  - 512 tokens on current 5.x models (incl. Opus 5.5, Sonnet 5.5);
  - 1,024 on Opus 4.x/Sonnet 4.x;
  - 4,096 on Opus 4.5/4.6/Haiku 4.5.
- **Prices (multiples of the base input price):**
  - 5-minute cache write 1.25×; 1-hour cache write 2×.
  - Reads 0.1× on most models, 0.05× on Opus 5.5 and Sonnet 5.5.
- **Limits:** up to 4 breakpoints per request; the 5-minute TTL refreshes on each use.
- **Tool use system prompt overhead:** about 286 tokens (Opus/Sonnet/Haiku 5.5 with `auto`), up to 675 on Opus 4.7. Source: https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview [checked]
- **Tool search and caching:** deferred tools are excluded from the cached prefix, so tool search does not break caching (Anthropic, [checked]).
- **Dynamic tool sets and caching:**
  - Dynamic ReAct notes that a fixed tool set "enables caching" but degrades in long conversations [checked].
  - Toollery found the billed-cost gap vs. full-library prompting *inconclusive* once caching was accounted for [checked].
- [judgment] Caching mostly removes the dollar cost of a stable tool list, but **not** the accuracy cost (context rot, confusion) or the context-window cost.

---

## 8. Context rot: long context degrades performance

- **Chroma "Context Rot" (Jul 14, 2025):** https://www.trychroma.com/research/context-rot [checked]
  - Covers 18 models, incl. GPT-4.1, Claude 4, Gemini 2.5 and Qwen3. Reliability falls as input length grows.
  - Distractors compound the drop: one distractor hurts, and four hurt more.
  - Low question-to-answer similarity degrades faster with length.
  - LongMemEval: focused prompts (about 300 tokens) scored significantly higher than full prompts (about 113K) for all model families. Claude showed the largest gap, mostly from abstentions.
  - Relevance to tools: near-duplicate tool descriptions act as distractors.
- **"Context Length Alone Hurts LLM Performance Despite Perfect Retrieval" (EMNLP Findings 2025):** https://arxiv.org/abs/2510.05381 [checked]
  - Drops of 13.9%–85% as input grows, even when irrelevant tokens are whitespace or masked.
  - Reciting the evidence first recovers up to 4% (GPT-4o on RULER).
- **NoLiMa (2025):** https://arxiv.org/abs/2502.05167 [checked]
  - At 32K tokens, 11 of 13 models fell below 50% of their short-context baseline. GPT-4o went from 99.3% to 69.7%.
- **"Lost in the Middle"** (Liu et al., TACL 2024, https://arxiv.org/abs/2307.03172) [memory]: models use information at the start and end of the context better than in the middle.
- **MCP-Universe:** tokens grow fast with each step, and a summarization agent helped only some domains. [checked]
- [judgment] Tool definitions sit at the very start of the context, which is a favoured position. But every token there pushes the working context toward the length where degradation starts, and overlapping definitions act as distractors.

---

## 9. Measurement: tokens, not bytes (but track both)

- **Tokens** are what drive billing, context window use, caching thresholds and the Anthropic thresholds above ("10K tokens", "10% of context").
  - Measure them with Anthropic's `count_tokens` endpoint, which accepts the `tools` parameter. It is free, has separate per-minute rate limits, and returns an *estimate* that may differ slightly from actual usage. https://platform.claude.com/docs/en/build-with-claude/token-counting [checked]
  - Measure the *marginal* cost: count with all tools minus count with none, per tool. This includes the tool-use system prompt overhead (about 286 tokens on 5.x models).
  - [memory] Tokenizers differ across model generations, and newer Claude tokenizers are reported to produce more tokens for the same text. Re-measure when the target model changes.
- **Characters** still matter, because Claude Code enforces *character* limits on descriptions:
  - 4,096 characters upfront, 16,384 when deferred;
  - 50K characters for text results.
  - Track both numbers.
- **Bytes** are a weak proxy. [judgment] JSON Schema punctuation and long identifiers tokenize differently from prose, so byte counts can mislead by tens of percent.

---

## 10. Guidance for a personal-OS MCP server

Context: the server is used mainly by Claude (Claude Code and Cowork), has 9 general batch tools today, and will grow to 20–40 with plugins. Unless marked, the guidance below is [judgment] built from the evidence above.

### Always-loaded set
- **Count:** keep about **5–10 tools** always loaded, never more than about 15.
  - Evidence: Anthropic says keep 3–5 most-used tools non-deferred and defer above 10. OpenAI says fewer than 20. Claude degrades beyond about 30–50.
  - The current 9 general batch tools sit at the edge of this range. That is fine *if* they don't overlap.
- **Size:** target **≤ about 5K tokens** total for always-loaded definitions, and keep a hard CI ceiling at about 10K tokens (Anthropic's deferral threshold).
  - Per tool, aim for about 200–600 tokens: 3–5 sentence descriptions with clear use / don't-use guidance.
  - Add `input_examples` only to complex tools (about 100–200 tokens each).
  - Stay well below Claude Code's 4,096-character upfront description limit.
- **Marking:** mark core tools with `_meta["anthropic/alwaysLoad"]: true`.
  - Otherwise, in Claude Code with tool search on by default, *all* of the server's tools are deferred and only their names plus the server instructions are visible.
  - That may be fine for the plugin tools, but core tools should not pay a search step.

### When to defer
- Defer all plugin tools by default (20–40 total crosses every threshold above). Allow a plugin to request always-load only by explicit allowlist.
- Write **server instructions** that say which tasks this server handles and when to search for its tools. This is the only thing Claude sees about deferred tools besides their names.
- Use **namespaced names** (`plugin_resource_action`) and put searchable keywords in the first sentence of each description. Tool search runs regex or BM25 over names, descriptions and argument text, and Claude Code matches only within the shorter character limit.
- Don't swap tools in and out mid-session via `list_changed` just to save tokens. It invalidates the whole prompt cache. Prefer the client's `defer_loading` and tool search, which keep the prefix cacheable.

### Consolidation
- Keep one tool per resource or workflow, with an `action` enum. Avoid one god-tool, and avoid two tools whose descriptions overlap (the confusion-gap and catch-all findings).
- For bulk work, keep the batch tools, or add a single code-execution or "plan" path. Code-as-action wins mainly on fan-out (about 120× fewer tokens in one benchmark, −37% in Anthropic's PTC). It isn't worth a sandbox for single calls.
- Return concise responses by default, with a `response_format` or detail parameter. Paginate, and stay under 10K tokens per result (Claude Code's warning line); its default ceiling is 25K.

### CI tests (no LLM needed, so they suit free Actions)
1. **Token budget:**
   - Count tokens per tool and for the always-loaded total via `count_tokens`.
   - If no API key is allowed in CI, use a recorded per-model chars-per-token ratio, re-calibrated by hand.
   - Fail on total always-loaded > 10K tokens or any single tool > about 1.5K. Warn above 5K total.
   - Post the per-tool diff on each PR.
2. **Character limits:** every description ≤ 4,096 characters if upfront and ≤ 16,384 if deferred; server instructions ≤ 4,096.
3. **Determinism and cache stability:** `tools/list` output must be byte-identical across two runs. Tools must be sorted. No timestamps, counts or environment-specific text in descriptions.
4. **Lint:**
   - namespace prefix present;
   - description has at least 2 sentences and a "use when / don't use when" clause;
   - no vague parameter names;
   - every enum value documented;
   - every `input_examples` entry validates against its schema.
5. **Overlap check:** embed all descriptions (or use TF-IDF) and fail if any pair's cosine similarity is above a tuned threshold. This catches near-duplicates before they cause confusion.
6. **Retrieval eval (offline, cheap):** keep a golden set of about 50–100 natural user requests, each mapped to the correct tool. Run BM25 and regex search over the tool catalog the same way Claude's tool search does, and require Recall@5 ≥ 0.95. This guards the main failure source (about 50% of failures in LiveMCPBench).
7. **Response size:** for fixture data, each tool's default output must stay under 10K tokens and 50K characters, and errors must be actionable text.
8. **Selection eval with an LLM (optional, scheduled or manual, not per-PR, because API calls cost money):**
   - Run the golden set through Claude with (a) core loaded and plugins deferred, and (b) everything loaded.
   - Track selection accuracy, tool-call count, input tokens and latency. Re-run when the tool count crosses 15, 25 and 40, and when the model changes.

---

## Source list

### Papers
- https://arxiv.org/abs/2505.03275 (RAG-MCP)
- https://arxiv.org/abs/2411.15399 (Less is More)
- https://arxiv.org/abs/2508.14704 (MCP-Universe)
- https://arxiv.org/abs/2508.01780 (LiveMCPBench)
- https://arxiv.org/abs/2508.20453 (MCP-Bench)
- https://arxiv.org/abs/2508.07575 (MCPToolBench++)
- https://arxiv.org/abs/2606.17519 (Superhuman, enterprise agent routing)
- https://arxiv.org/abs/2605.24660 (Meta, how many tools)
- https://arxiv.org/abs/2609.22218 (Toollery)
- https://arxiv.org/abs/2506.01056 (MCP-Zero)
- https://arxiv.org/abs/2505.06416 (ScaleMCP)
- https://arxiv.org/abs/2509.20386 (Dynamic ReAct)
- https://arxiv.org/abs/2507.16044 (REST to MCP)
- https://arxiv.org/abs/2307.16789 (ToolLLM)
- https://arxiv.org/abs/2305.15334 (Gorilla)
- https://arxiv.org/abs/2402.01030 (CodeAct)
- https://arxiv.org/abs/2608.06370 (Bitter Lesson of Tool Calling)
- https://arxiv.org/abs/2602.14878 (smelly MCP tool descriptions)
- https://arxiv.org/abs/2510.05381 (Context Length Alone Hurts)
- https://arxiv.org/abs/2502.05167 (NoLiMa)
- https://arxiv.org/abs/2307.03172 (Lost in the Middle) [memory]

### Lab blogs, benchmarks and docs
- https://www.anthropic.com/engineering/advanced-tool-use
- https://www.anthropic.com/engineering/code-execution-with-mcp
- https://www.anthropic.com/engineering/writing-tools-for-agents
- https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool
- https://platform.claude.com/docs/en/agents-and-tools/tool-use/implement-tool-use
- https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview
- https://platform.claude.com/docs/en/build-with-claude/prompt-caching
- https://platform.claude.com/docs/en/build-with-claude/token-counting
- https://code.claude.com/docs/en/mcp
- https://developers.openai.com/api/docs/guides/function-calling
- https://blog.cloudflare.com/code-mode/
- https://www.trychroma.com/research/context-rot
- https://gorilla.cs.berkeley.edu/leaderboard
- https://gorilla.cs.berkeley.edu/blogs/8_berkeley_function_calling_leaderboard.html
- https://github.com/github/github-mcp-server
- https://towardsdatascience.com/code-mode-vs-tool-calling-benchmarks-find-a-16-tool-crossover/
