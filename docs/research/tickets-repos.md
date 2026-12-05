# FlynnOS tickets MCP: what to take from sea-lite, MWS and S.A.W.

Read-only research, 2026-12-05. Input: docs/source/2026-12-05-tickets-1.md. Nothing pushed. Paths: SL = isokron-ai/sea-lite (b536cc1), MWS = isokron-ai/mcp-write-safety (7c86d05), SAW = rafe-walker/sawbones-labs.
**SAW clone was stale.** Local main was 1297da4; origin/main is 68e91c5 (+40 commits, most of Phase B). I fetched (no checkout, no push) and read origin/main via `git show`.

## 1. sea-lite (TypeScript, Apache-2.0, MCP 2026-07-28 on the v2 SDK)

- **Batched atomic writes.** `sea_apply` writes up to 50 tickets and 100 typed links all or nothing (schemas.ts:110-166, tickets.ts:483-575). Tickets carry batch-local `ref`s, and links join refs or existing ids; an existing `from_id` needs its claim token. `templates` (`for_each`, `{i}` `{value}` `{ref}` `{prev}`) expand on the server before validation (templates.ts:66). The cycle check runs over batch edges plus existing ones (cycle-check.ts:40). Errors list every problem with a location such as `templates[0] item 3 (t03) links[1]` (CHANGELOG 0.5.0). The result is compact, `{created:{ref:id}, links}`, unless `verbose` (tickets.ts:576). Measured: a 21-ticket/39-link epic fell from ~4.8k to ~1.6k tokens, and to ~0.4k with a template (CHANGELOG 0.5.0).
- **Dry run.** Every write has `dry_run`, which validates and returns the expanded plan. There is no plan id and no "commit this plan" step. Terminal transitions dry-run first, then ask through MRTR form elicitation, or fall back to `confirmation_required` + `confirm:true` (server.ts:598-669).
- **Idempotency.** Keys on create, apply, update, transition and link are stored on the hash-chain event. A replay returns `replayed:true`. The key is bound by `request_hash` (RFC 8785 JCS, ignoring key, dry_run, verbose, confirm, tokens and caller), so a mismatch is `invalid_input/request_mismatch`. Bulk item k is keyed `<key>#k` (docs/MODEL.md "Idempotency"; core/idem.ts:31-80). E1: a retry after a dropped response duplicated 30/30 without a key and 0/30 with one (isokron-site research/send-the-change-not-the-object.md).
- **Multi-agent.** Claim fencing: a 32-byte token is shown once and stored as a sha256 hash. Leases default to 900 s (max 3600) and renew on any tool call. Expiry is lazy and swept by `sea_next` (core/fence.ts:37-105; MODEL.md "Fence semantics"). There are path-scoped claims (`scope_conflict` names holder, overlap and expiry), `wait_seconds` with progress notifications instead of sleep-polling (CHANGELOG 0.6.0: half the turns, fairness 4/0 → 2/2), hand-off notes that route the ticket to another agent first, per-session identity, and per-actor HTTP tokens. `row_version` + optional `expected_version` → `version_conflict`, carrying current_version and the current fields as JSON (core/repo.ts:201-212). Every write is one `BEGIN IMMEDIATE` transaction plus a kronicle-lite hash-chain event; tables are projections rebuilt from events (MODEL.md).
- **Token-efficient reads.** `serve --core` publishes 9 of 15 tools with short descriptions and leaner schemas: tools/list fell from 59 KB to 11.7 KB (server.ts:84-94, model/publish.ts). `sea_list` has `view: compact|full`, a cursor, and a 256 KiB response budget with `budget_truncated` (test/response-budget.test.ts). JSON text is unindented. `sea_get` adds peer titles on links and `legal_next`. `sea_history since_seq` serves as a change feed. There is a `sea://tickets/{id}` resource. **Missing:** field selection, multi-get, summaries/aggregates, and bulk mutate by filter (ROADMAP "Next").
- **Tool surface.** 15 `sea_*` tools. All four annotations are set explicitly (server.ts:165-167). Every tool has an outputSchema. Instructions are capped at 512 characters. Catalog cache hints are on. `sea_finish` (outcome + note + commit + release in one call) cut closing calls.
- **Errors for agents.** A closed set of 21 codes (core/errors.ts) as `{error, message, details}` with `isError`. `illegal_transition` carries `legal_next`; `already_claimed` and `scope_conflict` name the holder and expiry.
- **Skills/hooks.** skills/work-queue/SKILL.md covers the claim → scope → work → finish loop. hooks/ has a PreToolUse scope-check, PostToolUse heartbeat, WorktreeRemove and a git pre-commit guard.
- **What didn't work / limits.** The README "Limitations" section lists several. Fencing is cooperative, and actors on stdio are self-asserted. The edit hook can't see Bash edits. A quiet holder loses its lease. The operator role is self-asserted, so agents could approve their own audits (SL-9). There were 38 MiB responses before the byte budget (P2-03), lost CLI tokens under concurrency (C2-02), and a misspelt flag that silently dropped a lock (SL-1). `--core` hides tools, so agents must switch profiles. The precondition is optional, so it relies on the claim fence instead.

## 2. MWS 0.9 (spec CC BY 4.0, code Apache-2.0; draft, comments close 2026-12-16)

**No levels, no "compliant".** Results are per requirement × write path, and totals are forbidden (mws.md §5.2). There are 37 requirements in 10 areas (Annex C):
- **UPD-1/2 (MUST):** a patch changes only the named fields; list edits address by identity, not position.
- **CONC-1…6:** never bypass concurrency control by default; refuse stale writes; concurrent edits to different fields both survive; a conflict is an error that is not applied and says so; disclose what isn't protected; the conflict carries the state **as JSON/quoted** or says "read again".
- **TGT-1…3:** honour scope args; an empty or match-all selector ≠ everything; a create never overwrites.
- **RES-1…4:** success only if the state is in effect; a failure is an `isError` that says what remains applied; a create returns its id even on later failure; SHOULD return a receipt.
- **ATOM-1 (MUST):** a partial outcome names what was applied. **ATOM-2 (SHOULD):** all-or-nothing.
- **RETRY-1 (SHOULD):** idempotency key on creates. **RETRY-2 (MUST):** at most once; first outcome replayed; changed args refused. **RETRY-3:** nothing applied before `input_required`.
- **IN-1…7:** no meaning-changing coercion; unknown args never silently dropped (SHOULD: rejected); declared constraints enforced; errors name the argument.
- **CFG-1…4:** safety settings fail closed; read-only mode blocks every write.
- **ANN-1…5:** hints are true and explicit. **SEC-1:** no credentials in results.

Preview, dry-run and confirmation are not requirements. They appear as Annex B patterns (B-7 validate-then-write; RETRY-3 accepts draft→commit). B-9 defines `write-result/0.1` (spec/shapes/write-result-0.1.schema.json): `outcome` (applied, not_applied, partial, unknown, accepted), `repeat` (no, yes, same_key, same_version, read_first), per-item `items[]`, `changed` JSON pointers, `conflict`, `read_with`, `version_argument`, `replayed`.

**Conformance kit.** `@mcp-write-safety/writecheck` 0.1.0 (Node) runs black-box and proxy-assisted tests against a declared manifest. The sample server `tiny-tracker` is itself an issue tracker with one switchable defect per requirement, a ready template for our test fixtures.

**mcp-check rubric 2.3.0** (isokron-site/public/mcp-check/rubric.md, 77 checks): spec-2026-07-28 MUSTs, the Anthropic and OpenAI directory rules, poisoning/hidden text, schema quality (param descriptions, enums, `additionalProperties:false`, outputSchema, pagination, near-duplicate descriptions under 85% Jaccard, namespace prefix, descriptions of at least 40 characters), and write-surface guard coverage (retry key on create, `expected_*` precondition on update/delete, `dry_run`/`confirm` on delete).

**Research on how agents fail at writes** (public/research):
- Unquoted state in a conflict error led Haiku to resend old data under the new version: 38/48 lost; quoted or JSON: 0/48. A bare "update failed" also gave 0/48, because the agent re-read.
- After a loss, none of the 59 final agent messages disclosed it: check the record, not the summary.
- 31/100 popular servers return failures without `isError`, and 39/42 web wrappers have no "unknown" outcome.
- Batch tools cut calls 36→8, but a bigger catalog cost +44% tokens on single-object tasks.
- PostHog receipts returned 61k tokens where 4k were needed: return id, version and changed from/to only.

### Checklist our server must pass
1. Patch semantics only. No whole-object replace without `expected_version` + a full (`v:`) read.
2. Every read returns a version. Every update/delete/transition takes one and refuses a stale write (`conflict`, `isError`, not applied, current state as JSON, the read to run, who changed it).
3. No `force`/overwrite argument on by default.
4. Batch: all-or-nothing in one DB transaction; on refusal, one item per problem with its location.
5. `idempotency_key` on every write, bound to a JCS request hash; replay returns the first receipt; a reused key with a different request is refused; a lookup by key exists.
6. Strict input: `additionalProperties:false`, no coercion, typed `argument_errors`.
7. An empty or match-all filter on a bulk mutate is refused unless explicit; bulk mutate is dry-run → plan id → commit.
8. Every write result is `write-result/0.1` in `structuredContent` plus a complete text mirror; creates return ids even on partial failure; `unknown` is used honestly.
9. Explicit, honest annotations on every tool; read-only mode blocks all writes; config fails closed.
10. No secrets in results (tokens shown once, at claim only, as sea-lite does).
11. Byte/token budgets on every read; cut results say `truncated` and give the narrowing argument.
12. CI: writecheck against our server, mcp-check grade, the official MCP conformance suite (the S.A.W. CI already runs the last two).

## 3. S.A.W. / T.R.I.A.G.E. (Rust, Apache-2.0)

- **MCP architecture.** `sawbones-mcp` is a hand-written JSON-RPC-over-stdio subset on serde_json, not rmcp. The reason is that rmcp's build.rs rewrote git hooksPath (sawbones-mcp/src/lib.rs "Why not rmcp"). DECISIONS.md:106 says to use rmcp behind an adapter, and design §14 says that reason may be gone. The real server is `sawbones-mvp-host` (`saw-bench`, a daemon with a thin proxy, 12 tools). It implements the `Backend` trait over sawbones-mcp's loop and `Envelope`. It serves 2026-07-28 `server/discover` plus the older `initialize`. The only transport is stdio via a restricted SSH command; no transport auth yet (#211); one Unix user per principal.
- **Phase A (done):** orient, inventory, describe, read, session_query, explain, render (bench-drawn PNG charts with budgets), wait_for; the v1 result shape (host lines, a latch line, an omissions line, then fenced outside text, with sterile `structuredContent`); `v:`/`pv:` version tokens that never recur after A→B→A (mvp-host/src/shape.rs); typed handles (`rd-N`, `pl-N`, `jr-N`…); MCP conformance and mcp-check in CI. The first model benchmark (docs/benchmark-results/phase-A.md): Opus met every target in 30/30 runs at about $1.76.
- **Phase B (in progress):** done are signed config, the hash-chained intent journal (intent synced before any effect; one writer via a file lock; head mirror; settle after a crash; journal/mod.rs), idempotency keys (#447: scoped per principal, bound to the plan digest, the index rebuilt from the journal, `session_query {idempotency_key}` lookup, released on refusal before any effect), a fault-injecting simulator, and a write checker. **`plan` was merged in #488:** it runs the real validation with the effect stage removed. A fully valid list gets `pl-N` (single use, 600 s, bound to its principal, a digest over steps, versions and vocabulary) plus `next_call`, and a refused list gets no id. Guarantees are `all_or_nothing` and `ordered_stop` (`compensated` is named but not built). Irreversible steps go last; staged records are written last (plan/mod.rs:1-40). **Next:** `invoke_safe` (#449) commits a plan with the key checked first. Holds (`hold.acquire`, ttl ≤ 900 s, `locked`/`held_by`) are the multi-agent primitive.
- **Receipt.** `structuredContent.mws` = write-result/0.1, plus `.saw` (guarantee, from/to values, proof verdict, journal entry + sha256); conflicts never suggest a resend (design §9.4).
- **HWS.** "HWS" is **Hardware Write Safety 0.1**, Joshua's own working standard in sawbones-labs/standards/hws/0.1 (56 requirements in 13 areas). It is not an Anthropic MCP spec. It applies to tickets only where a ticket action actuates hardware.
- **Reuse.** The workspace has `publish = false`, and every crate is marked PROVISIONAL. Git deps (`git=…, package="sawbones-mcp"`) are technically possible, but sawbones-mcp pulls in the interlock, supervisor, sim-modules and ed25519 crates, and its Envelope is built around the bench latch. **Depend on nothing; copy patterns under Apache-2.0 with NOTICE.** Candidates for copying are the planner design (plan digest, next_call, guarantees), the journal invariants, the version-token scheme, the result-shape builder rules, the per-client "each half complete" golden test and the CI conformance bridge. The shared contract is design §12 (loop, receipt, plans, idempotency, versions, authority, budgets).
- **Prior agreements.** In everything-app, D-165: the S.A.W. contract is FlynnOS's *working* design, "decided for real only when App Safety opens (before stage 7)"; write-result is a reply only, and the ledger stays the truth. D-073: no S.A.W.-specific work. **Conflict to raise:** Joshua now wants the tickets MCP built "on top of" S.A.W., ASAP. That brings the contract forward ahead of stage 7, so either D-165.1 is amended for the tickets surface, or tickets adopt only the generic contract items and nothing S.A.W.-specific.

## What the FlynnOS tickets MCP should reuse or adopt
1. **The contract loop** (SAW §4/§12): `orient` → read → `plan` → commit → wait. `plan` is a read that returns `pl-N` + `next_call`; this is Joshua's "what happens if I do this", and better than sea-lite's bare `dry_run`.
2. **sea-lite's `sea_apply` model inside `plan`**: refs, links to existing ids, templates, cycle check, every error located, and a compact `{ref:id}` result, so a whole epic with children, fields and tags is one plan plus one commit.
3. **The write-result/0.1 receipt** at `structuredContent.mws`, with a complete text mirror, `changed` pointers and from/to values, pointing at the ledger entry (D-165.2).
4. **Idempotency:** a required key, a JCS request hash, replay, a refusal for a reused key, lookup by key, and the key checked before the plan id. Outbox entries keep their first verdict (D-165.3).
5. **Versions:** `v:`/`pv:` opaque tokens on every read; required on replace, delete and list-set; conflicts as JSON with who and what changed.
6. **Multi-agent:** sea-lite claims and leases with activity renewal, `wait_seconds` with progress, hand-off notes and per-session identity, plus SAW's per-principal holds and per-principal identity.
7. **Token economy:** a core profile (≤ ~12 KB tools/list), `response_format` concise|detailed, field selection plus multi-get (sea-lite lacks both), cursors, a byte budget with `truncated`, and summaries plus handles.
8. **Visuals:** a server-drawn `render` (PNG with no structuredContent and a text legend; SAW render.rs) for burndown, graph and status charts, since Claude Code is reported to drop images that come beside structured content.
9. **Rust stack:** decide rmcp (per SAW DECISIONS.md:106, behind an adapter) or a hand-rolled loop; serve 2026-07-28 plus the older `initialize`; build on SQLite with a hash-chained event log as in sea-lite/kronicle.
10. **CI on public runners:** writecheck (tiny-tracker as the fixture pattern), the mcp-check grade, and the official MCP conformance suite.
11. **Ship a skill + hooks** like sea-lite's work-queue skill and its scope-check/heartbeat hooks.
