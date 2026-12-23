# FlynnOS kernel: build spec (v1)

Status: **buildable spec** for issue #61 (K-0, epic #60), under decision F-014 (PR #59). It defines TRON (the single writer), the rules layer, SENTRY, provenance stamps and the proofs, and splits the work into K-1 to K-4 (#62 to #65). Points that need the owner are in §8.

Inputs: F-001 to F-014; `tickets-spec.md` (WP-1 to WP-12); the code on `main` (`disc`, `trail`, `flynnos-items`, `flynnos-mws`, `flynnos-mcp`, `flynnosd`, now GRID, `gridd`) and PR #45 (`wp1-registry-numbering`); the shared `mws-engine` (S.A.W. #545 on main, #564 pending: `Problem.message`, `prepare(.., earlier, ..)`, `JournalError::{Unknown, Invalid, IdTaken}`); and the pre-reset design (TRON, DISC K0, CLU (then SARK K1 and LASER v2), SENTRY (then USER RIGHTS), the provenance order), which is history: its OS ideas are kept, its ceremony (GIBBS, blind twins, rule cards, a SQL second engine) is not.

Words: **kernel** = DISC + TRON. **TRON** = the crate `flynnos-tron`: the one commit path, the runner of CLU (the rules layer, crate `clu`), SENTRY and provenance stamping. **Plugin** = a crate that registers kinds, ops, link rules and a rule pack (tickets, assets, links, projects, blobs, later lists, calendar, notes).

Names (F-019): the service is GRID (`gridd`, was `flynnosd`); the rules layer is CLU (was SARK/LASER); the rights and provenance layer is SENTRY (was USER RIGHTS). **None of the renames has landed.** On main the service and binary are still `flynnosd`, the junk generator (DEREZ) is still `flynnos-junk`, SENTRY (K-3, #64) and FLYNN KEY (K-6, #70) are not built, and TRON, CLU, DISC, TRAIL, I/O TOWER, RECOGNIZER, LIGHTCYCLE and PORTAL already have their final crate names (`flynnos-tron`, `clu`, `disc`, `trail`, `iotower`, `recognizer`, `lightcycle`, `portal`). Where this spec says `gridd`, read `flynnosd` until one rename PR lands; paths and test names below show the old names. The built/not-built list is in `docs/design/names/README.md`.

---

## 1. Why, and the shape

Today every write goes through `ItemStore` (one mutex, one DISC batch per write), but there are eleven public write methods on it (`commit`, `commit_checked`, `comment`, `comment_many`, `claim`, `renew`, `release`, `release_many`, `journal_only`, `hold_acquire`, `hold_release`), two engines call them (the interim one in `flynnos-mcp/src/interim.rs` and the mws bridge in `flynnos-mws`), every record is stamped `ai_guess` by hard-coded constant, the seal's rule fingerprint is zeros, and plugin checks live in `Schema::validate`, which sees one record at a time. The kernel closes those gaps:

```
callers:   MCP (flynnos-mcp)   CLI (flynnos)   web view (later)   connectors (later, own processes)
               │                    │                │                    │
               └────────────── Principal + request ──┴────────────────────┘
                                         │
flynnos-tron   ┌─────────────────────────▼─────────────────────────────┐
(the kernel)   │ caps check → plan (mws-engine Domain::validate,        │
               │ validate_batch) → apply (engine commit → Journal::     │
               │ commit_atomic: versions, fences, rules re-check,       │
               │ provenance stamp, rule fingerprint) → one DISC batch   │
               │ SENTRY: cancel, export (own paths, no rule hook)  │
               └───────┬──────────────────────────────┬────────────────┘
                       │ owns the only ItemWriter      │ hands out ItemReader
flynnos-items   planner + projection + ItemWriter     reads (find, get, brief)
disc, trail     ledger, chain, replay, upcasters
```

Rules (hard):
1. **Exactly one writer.** Only `flynnos-tron` holds an `ItemWriter`. Nothing else in the workspace can append to the ledger of a running box.
2. **One commit path.** Plan then apply, through `mws-engine`, into one atomic DISC batch (items, links, claims, the engine's journal record, the seal). Fused writers (`capture`, `comment`, `record`, F-012 #1) and claims use the same path in one call.
3. **TRON hosts the engine, it does not copy it.** Plan ids, idempotency, journal intent and outcome, version tokens, holds and the `write-result/0.1` receipt come from `mws-engine`. TRON supplies the `Domain`, `Journal` and `HoldStore` (today's `flynnos-mws` code) and the rules.
4. **Time and randomness are injected** (as in DISC and `ItemStore` today). TRON never reads a clock or an RNG itself.

## 2. TRON: boundary and API

### 2.1 Crates after the refactor

| Crate | Before | After |
|---|---|---|
| `flynnos-items` | store with 11 public write methods | `ItemStore::open` returns `(ItemReader, ItemWriter)` once. `ItemReader` (cheap clone): `read`, `head`, `plan` (pure validation, effects, reads). `ItemWriter` (not `Clone`, not `Sync`-shared, `#[must_use]`): the write methods, each taking a `Stamp` (§5) instead of the hard-coded label. |
| `clu` (new, K-2) | — | Rule types, `Look` (read view of before and after), the evaluator, fingerprints. `std` + `flynnos-items` types only, no `mws-engine`, so plugins depend on it cheaply. |
| `flynnos-tron` (new, K-1) | — | Owns the `ItemWriter`; contains the code of `flynnos-mws` (moved: `domain.rs`, `journal.rs`, `holds.rs`, `principal.rs`) and of `flynnos-mcp/src/interim.rs` (moved, deleted at WP-12); caps, rules runner, rights, stamping. Deps: `flynnos-items`, `clu`, `mws-engine`, `serde`, `serde_json`. |
| `flynnos-mws` | the bridge | removed (its tests move to `flynnos-tron/tests/conformance.rs`) |
| `flynnos-mcp` | calls `store.plan`, `comment_many`, `claim`, `renew`, `release*` and the interim engine | holds `Arc<Tron>` and an `ItemReader`; no write calls, no engine code. Tool shapes do not change. |
| `gridd` | opens the DISC file store | takes the data-dir lock, opens the store, builds the `Registry` and rule packs, builds `Tron`, serves MCP, CLI socket and later the web view; `export` calls `Tron::export` (works with the service running). |

`import` stays outside TRON: it restores a whole ledger into an empty data dir (refuses a non-empty one), verifies the archive checksums and replays the chain. It never appends to a live ledger, so it is not a second writer.

**Enforcement of "one writer":**
- type level: `ItemWriter` has no public constructor except the one `open` returns, and `Tron::open` consumes it;
- process level: the single-instance lock on the data dir (`flynnos-platform`), taken by `gridd` before it opens the store;
- CI: a test in `flynnos-tron/tests/one_writer.rs` greps the workspace sources and fails if `ItemWriter` or `disc::append` is named outside `flynnos-items`, `flynnos-tron`, `disc*`, `gridd/src/archive.rs` (import) and tests.

### 2.2 Principals and channels

```rust
pub struct Principal {
    pub agent: String,       // "claude", "smoke-bot-3", "owner", "conn:victron"
    pub session: String,
    pub role: Role,          // Owner | Agent | Connector
    pub channel: Channel,    // Mcp | Cli | Web | Connector | Kernel
}
```

TRON, not the caller, maps the channel to a role and a label ceiling (§5.2). MCP is always `Agent` (identity self-asserted under F-007); a connector process is `Connector`; the local CLI running as the data dir's owning OS user (checked by socket peer credentials) is `Owner`; the web view is `Owner` only after real sign-in (stage 2, F-011 #3). `Kernel` is TRON's own writes (spawned recurrence copies, rights records).

**As built (updates this section):**
- **Roles.** `Role` is `Owner | Agent | Connector | Human`. **`Human`** (#201) is Flynn writing through a trusted app (first the native Mac app, removed since, F-056) without an owner proof: the ledger records it as its own role under the reserved name `flynn`, but every "is this the owner" check says no and every "may this role run the op" check treats it as an `Agent` (F-032 #1). Only a key's forced command `--human flynn` makes it.
- **Owner is never inferred** from a channel, a name or the OS user (F-015 #6). A CLI or web caller becomes the owner only through `Tron::owner`, which checks an `OwnerProof` with the configured `OwnerVerifier`; the line above that makes the local CLI `Owner` by peer credentials is **superseded**. MCP is never the owner.
- **Interim: owner by local root** (#204, `docs/design/owner-local-root.md`). Until K-6 (#70, FLYNN KEY with Touch ID) exists, the service registers a `LocalRoot` verifier and `flynnosd owner ...` offers a proof: being root on ARCADE. K-6 replaces it. Nothing in this spec depends on the interim.
- **Not designed yet:** K-6's proof flow for PORTAL (the one Touch ID per PORTAL session that F-032 #2 needs). It needs its own design pass (key in the Secure Enclave, a challenge that names the session, how PORTAL carries the proof without MCP carrying it) before #70 starts.

### 2.3 API (sketch)

```rust
impl Tron {
    pub fn open(w: ItemWriter, r: ItemReader, reg: Registry, packs: Vec<RulePack>,
                cfg: TronConfig, clock: Arc<dyn Clock>, rng: Arc<dyn Rng>) -> Result<Tron, OpenErr>;
    pub fn reader(&self) -> ItemReader;

    // the commit path (engine-backed)
    pub fn plan(&self, who: &Principal, ops: &Value, claim: Option<Presented>) -> Result<PlanOut, Refusal>;
    pub fn apply(&self, who: &Principal, plan_id: &str, key: &str) -> Result<Receipt, Refusal>;
    pub fn write(&self, who: &Principal, w: Fused, key: &str) -> Result<Receipt, Refusal>; // capture | comment | record
    pub fn claim(&self, who: &Principal, req: ClaimReq, key: &str) -> Result<Vec<ClaimGrant>, Refusal>;
    pub fn release(&self, who: &Principal, req: ReleaseReq, key: &str) -> Result<Receipt, Refusal>;

    // SENTRY (§4): no plan, no rule hook
    pub fn cancel(&self, owner: &OwnerSession, targets: &[ItemRef], key: &str) -> Receipt;
    pub fn export(&self, out: &mut dyn std::io::Write) -> Result<ExportSummary, ExportErr>;

    pub fn rules(&self) -> &RuleSet;   // for the MCP tool that lists rules per kind
}
```

`Refusal` carries the engine's `Problem { step, at, code, message, fix }` list (S.A.W. #564) plus FlynnOS's `conflicts` and `legal_next`; the MCP layer renders it as today.

### 2.4 Plugin registration and write capabilities

A plugin registers once at startup, in `gridd`, through the WP-1 `Registry` extended by K-1:

```rust
pub struct Plugin {
    pub schema: Arc<dyn Schema>,          // kinds with id prefix, fields, link types (WP-1)
    pub ops: Vec<OpSpec>,                 // ops it handles and who may call them
    pub rules: RulePack,                  // §3; may be empty
}
pub struct OpSpec {
    pub op: &'static str,                 // "close", "confirm", "add_category", "answer"
    pub kinds: &'static [&'static str],   // kinds of this plugin the op applies to
    pub roles: &'static [Role],           // who may call it; default all three
    pub handler: fn(&Look<'_>, &SrcOp) -> Result<Vec<WriteRec>, Vec<Problem>>,
}
```

- A plugin never gets a writer. Its op handlers are pure: they read a `Look` and return `WriteRec`s; TRON stages them, runs rules and commits.
- TRON refuses an op on a kind no plugin owns (`not_supported`) and a role not listed (`not_permitted`), at the step, before any rule runs. Owner-only ops from the tickets spec map here: `answer`, top-level `add_category`.
- Registration refuses (and `gridd` will not start): duplicate kind, prefix or link type (WP-1 checks); a duplicate rule id; a kind with no **cancel target** (§4.1). Registration happens only at start; nothing is added or removed while running.
- **Caps are advisory for core ops until K-2.** K-1 checks caps on plugin ops only: a plugin op is replaced by the core op it stands for, and the batch's journal record names it (`plugin_ops: {"<op index>": "<op>"}`). A caller can still reach the same end state with the core op directly (an agent's `update` that sets `answer` instead of the owner-only `answer`). K-2 closes this with principal-aware rules on the net effect (a rule reads `principal()` and refuses the state, whatever op produced it); until then the owner-only ops are a guide, not a guarantee.
- How the planned plugins plug in: **links** (WP-2) registers the `LK` namespace, the link types table, and the cycle and cardinality checks as rules (`Acyclic`, `≤1 in_project`); **tickets** (WP-4) registers `FT` kinds, ops (`close`, `ask`, `answer`, `merge_tags`, `add_category`) and its pack; **assets** (WP-5) registers `AS`, `PL`, `RD`, the reading-is-immutable rule and the 0.9 confirm rule; **projects** (WP-6) registers `PJ`; **blobs** (WP-3/8a) registers `attach`/`detach` and the blob namespace. Their field-shape checks stay in `Schema::validate` (single-record shape); anything that looks at status, links, other records or the principal moves to the rule pack.

### 2.5 The commit path step by step

| # | Where | What | On failure |
|---|---|---|---|
| 1 | TRON | resolve principal → role, ceiling (§5.2); parse ops; expand `for_each` and `where` (WP-1) | `invalid_argument` with path |
| 2 | `Domain::validate` per step | caps (§2.4); field shape (`Schema`); plugin op handler; staged after-state recorded | `Check::Refused(problems)`, every problem with `step` and `at` |
| 3 | `Domain::validate_batch` | rules on the net effect (§3.3); link cycles; warnings | `BatchCheck.problems` |
| 4 | engine | plan id, digest, expiry, preview, versions read | engine codes |
| 5 | engine, on apply | idempotency key (replay returns the first receipt), plan binding, holds and fences | engine codes |
| 6 | `Journal::commit_atomic` (TRON's DISC journal), under the writer lock | versions (with the F-012 #2 merge-safe allowance); fences; **rules re-check if the head moved since the plan**; acyclicity; stamp labels; rule fingerprint into the seal; one `append_in_place` | `Conflict`, `Fenced`, rule refusal (§3.4); DISC refusal rolls back exactly |
| 7 | engine | receipt with minted versions | `Unknown` only when the store could not say whether it is durable |

Until the engine ships `plan` and `invoke_safe` (WP-12, #56), steps 4 and 5 run on the moved interim engine inside TRON, calling the same `validate`, `validate_batch` and `commit_atomic` code. WP-12 then becomes a change inside TRON only; MCP does not change.

## 3. The rules layer (CLU, formerly SARK / LASER; plain Rust)

CLU's crate is `clu`. The name is spelled in one place in code (`clu::NAME`), and refusal messages start with it (`CLU TK-001: …`).

### 3.1 One shape

Following the pre-reset LASER v2 reviews (all four external reviewers agreed): a rule is an **end-state invariant**, "no record may be in this bad state", judged on the batch's net effect, never on the moment of an op. "An epic can't close with open children" is written as "no done epic has an open child", which also stops the other routes to the same bad state (reopening a child under a done epic, moving an open ticket under one).

```rust
pub struct Rule {
    pub id: RuleId,             // "TK-001": plugin prefix + number, unique in the RuleSet
    pub rev: u16,               // bumped whenever `check` changes meaning; feeds the fingerprint
    pub says: &'static str,     // the sentence shown in refusals and in the rules list
    pub fix: &'static str,      // smallest change that passes
    pub code: RuleCode,         // IllegalState | NotPermitted | Cycle (closed set, §3.5)
    pub mode: Mode,             // Enforce | Shadow (shadow: a warning, never a refusal)
    pub watch: Watch,           // footprint: what can break it
    pub check: fn(&Look<'_>, ItemId) -> Option<Witness>,  // Some = this item is in violation
}
pub struct Watch {
    pub kinds: &'static [&'static str],   // seeds: touched items of these kinds ("*" = any)
    pub fields: &'static [&'static str],  // only when one of these fields changed ([] = any change)
    pub links: &'static [&'static str],   // or a link of these types was added or removed
    pub hop: Hop,                         // also re-check: None | Parent | LinkFrom(&'static str) | LinkTo(&'static str)
}
pub struct Witness { pub at: &'static str, pub others: Vec<ItemId> }   // field pointer + the records involved
pub struct RulePack { pub plugin: &'static str, pub rules: Vec<Rule> }
```

`Look` is a read-only view with `item(id)`, `before(id)`, `children(id)`, `links_from(id, ty)`, `links_to(id, ty)`, `group(item)`, `label_of(id, field)` and `principal()`. Transition rules use `before`; permission rules use `principal()`. Rules are plain functions: no macros, no I/O, no clock (the batch time is in `Look`), no allocation beyond the witness. Caps from the pre-reset LASER v2 kept in spirit: a rule reads its seed and **one hop** from it; anything wider (cycles, uniqueness across all items) is a named kernel primitive (`Acyclic(link_type)`, `AtMostOne(link_type, dir)`, `Unique(kind, field)`) with an index, not a free-form function.

### 3.2 Only tighten

- A rule can only say no. There is no allow verdict, no priority and no override, so the active `RuleSet` is the union of every pack's denials. Adding a pack can only shrink what is accepted; registration order does not matter (proptest, §6).
- Packs are added at start only; no API removes or edits a rule at runtime. A pack may watch other plugins' kinds (a tightening), never relax them.
- Kernel rules (`KR-001`, the reason for changing what the owner set, §5.3; rights are not rules at all) are part of every rule set.
- **Fingerprint:** SHA-256 over the sorted list of `(id, rev, mode)` of the active set, stamped into every seal's `rules` field (DISC already reserves it). Replay never re-judges old batches (all four reviewers); a nightly audit can re-run each batch under its own fingerprint later.
- **New violations only:** a batch is refused only if it **creates** a violation: some seed violates after the batch and did not before. A record that already broke a rule (data older than the rule, or a state a USER RIGHT produced) does not block unrelated edits to it, and a new rule never turns old data into a lockout. The pre-reset lifecycle is cut down to the `Shadow` mode: a rule added over real data can run as warnings first.

### 3.3 Where rules run

| When | What runs | Seeds |
|---|---|---|
| **per step** (`validate`) | caps, field shape, op handler problems. No invariants: an intermediate state may be temporarily bad ("set waiting" then "set waiting_on" as two ops is fine) | — |
| **whole batch** (`validate_batch`) | every `Enforce` and `Shadow` rule whose `Watch` matches, on before = live state at plan, after = staged state | items the batch creates or changes (filtered by `kinds`, `fields`, `links`), plus one hop per `Watch.hop` |
| **under the lock** (`commit_atomic`) | the same rules again, only if the ledger head moved since the plan; before = live state now, after = live state + effects | same seeds |

The under-lock re-check is what makes the F-012 #2 merge-safe allowance safe. A merge-safe change (tag, link, comment, reading, attachment) no longer conflicts on version, but it can still break an invariant together with this batch (agent B removes the only `about` link while agent A changes the ticket to `maintenance`). The version check lets A through; the re-check refuses it with the rule's code, not `conflict`, and `legal_next: ["plan"]`. A merge-safe op is never exempt from rules itself: B's unlink of the only `about` link of an existing maintenance ticket is refused at B's plan.

Why seeding is enough under concurrency: a violation at item x depends only on x and its one-hop neighbours; if this batch touched none of them, x evaluates exactly as it did when the other batch committed. The obligation this puts on rule authors (every reverse dependency is declared in `Watch.hop`) is tested by "seeded check = full check" (§6).

**UNKNOWN = refuse:** a rule that panics is caught (`catch_unwind` at the evaluator), logged, and counts as a violation with code `internal_error`; a missing field is a value, never a pass.

### 3.4 Refusals

Plan-time refusals are `mws_engine::domain::Problem { step, at, code, message, fix }` (S.A.W. #564 adds `message`):
- `code`: the rule's `RuleCode` from the closed MCP set (`illegal_state`, `not_permitted`, `cycle`), so no new codes;
- `message`: `"TK-001: An epic can't be done while a child is still open (FT-14, FT-15)."` (rule id, `says`, witnesses);
- `at`: JSON Pointer to the step and the witness field (`/ops/2/set/status`), placed on the **last step that touched the seed**;
- `fix`: the rule's `fix`.

All violations of a batch are returned together. Under the lock, `JournalError` (S.A.W. #564) has no refusal-with-code variant yet: TRON returns `Conflict { target: "TK-001: …", current: None }` (the item 16 workaround already used for cycles), and K-1 sends S.A.W. the ask for `JournalError::Refused { code, message }`. FlynnOS's MCP layer maps both to the same `Problem` shape.

### 3.5 Examples (tickets and assets packs)

```rust
// TK-001: no done epic has an open child.
fn epic_closes_last(l: &Look, id: ItemId) -> Option<Witness> {
    let e = l.item(id)?;
    if e.kind != "epic" || l.group(e) != Group::Done { return None; }
    let open: Vec<ItemId> = l.children(id).filter(|c| !l.group(c).finished()).map(|c| c.id).collect();
    (!open.is_empty()).then(|| Witness { at: "status", others: open })
}
pub const TK_001: Rule = Rule { id: RuleId("TK-001"), rev: 1, code: RuleCode::IllegalState, mode: Mode::Enforce,
    says: "An epic can't be done while a child is still open.",
    fix: "close or cancel the open children in the same plan, or move them out",
    watch: Watch { kinds: &["*"], fields: &["status", "kind", "closed", "voided", "parent"], links: &["parent"], hop: Hop::Parent },
    check: epic_closes_last };

// TK-002: a ticket in a waiting status says what it waits on.
fn waiting_has_reason(l: &Look, id: ItemId) -> Option<Witness> {
    let t = l.item(id)?;
    (l.group(t) == Group::Waiting && t.text("waiting_on").is_none_or(str::is_empty))
        .then(|| Witness { at: "waiting_on", others: vec![] })
}
// watch: kinds ["*"] of the tickets plugin, fields ["status", "waiting_on", "kind", "closed"], hop None
// ("closed": a reopen can bring back a waiting status; found by the K-2 property "seeded = full").

// AS-001: a maintenance ticket is about at least one asset.
fn maintenance_has_asset(l: &Look, id: ItemId) -> Option<Witness> {
    let t = l.item(id)?;
    (t.kind == "maintenance" && !l.links_from(id, "about").any(|to| to.prefix() == "AS"))
        .then(|| Witness { at: "links", others: vec![] })
}
// watch: kinds ["maintenance"], fields ["kind"], links ["about"], hop None
// (the seed is the ticket itself: adding or removing its link touches its link set).
```

Other rules already named in `tickets-spec.md` land as packs the same way: idea can't have children, `done` group ⇒ `resolution=done`, `≤1 in_project`, `blocks` acyclic (primitive), a reading never changes, non-owner confirm needs confidence ≥ 0.9, top-level category is owner-only.

## 4. SENTRY

F-014: cancel and export always work, and no rule may block them. The rights are **kernel code** in `flynnos-tron/src/rights.rs`, not rules and not data; no plugin can add, remove or hook them.

### 4.1 Cancel

- **Who:** the owner (`OwnerSession`, §5.2). An agent's cancel is an ordinary `close` through plan, apply and rules.
- **What:** for each target, its kind's **cancel target**, declared at registration: a status in the `canceled` group with `resolution=wont_do` (every ticket kind has one), or `void` for kinds without a canceled group (assets, places), or the kind's own (`dropped` for projects). A kind without one cannot register (§2.4), so every item is always cancelable. Canceling a canceled or voided item is a no-op that still returns a receipt. Cancel also covers the owner's other "stop" needs: a pending plan id (dropped) and any claim or hold (released).
- **What it skips:** plugin rule packs, other principals' claims and holds (they are broken: the claim generation moves on, so the holder gets `locked`/`claim_expired` on its next write), the version check (no `expected_version`), the provenance guard (the owner is the top label anyway).
- **What it keeps:** the target exists; the idempotency key; one atomic DISC batch with a seal; the owner stamp.
- **Report, not block:** the rules still run in report mode. Any rule the cancel leaves in violation is listed in the receipt as a warning (`rights_override: ["TK-…"]`) and the batch carries a `rights` journal record. Because rules refuse only new violations (§3.2), the canceled item never locks later edits.
- **Storage:** TRON keeps a ballast file in the data dir (`cfg.ballast_mib`, default 8). On `ENOSPC` it removes the ballast, retries a rights write once, and reports disk full. A cancel fails only if the store itself cannot append (reported as `unavailable`, never as a rule refusal).
- Not cascading by default: canceling an epic leaves its open children open and lists them (§8 Q3).

### 4.2 Export

- `Tron::export` writes the `flynnosx` archive (today's `archive.rs` format) from the **last sealed batch** of the ledger: raw DISC records plus blobs, not projections, so a broken projection, plugin or rule pack cannot break it.
- It reads through `ItemReader`/the file, never takes the writer lock, and does not check the store's `poisoned` flag; it works with the service running (today `gridd export` needs it stopped), while a long batch is in progress, and when rules failed to load.
- There is no export hook in any plugin or rule API, so nothing can veto it. Its only failures are the destination's I/O errors.

### 4.3 Tests (K-3)

- A `DenyAll` rule pack (every seed violates, every op refused) registered beside the real packs: owner cancel of every kind and export still succeed; an agent `close` is refused.
- Proptest: random worlds and random rule packs; for every existing item, owner cancel commits, the item ends in its cancel target, and the ledger verifies.
- Cancel while another agent holds a claim: succeeds; the holder's next apply is refused `locked`.
- Disk full (a `Store` with a quota): cancel succeeds through the ballast; export to a full destination fails with the destination's error and leaves the ledger untouched.
- Export with the store poisoned and with a projection that panics on replay: the archive is complete and `gridd import` verifies it.
- A kind registered without a cancel target: `gridd` refuses to start.

## 5. Provenance stamps

### 5.1 Levels

`outside (0) < ai_guess (1) < research (2) < document (3) < owner (4)`; these are DISC's `LABEL_*` constants, already in every record header. Outside means web, sensors and device readings; owner means confirmed by the owner. **Lowest wins:** a fact built from several inputs gets the lowest of their labels; DISC already stamps `min(draft label, ceiling)` and refuses `document`/`owner` without a basis.

### 5.2 Who sets them

The caller may only ask for a label (`prov` on a step, default `ai_guess` for agents); TRON decides the **ceiling** from the principal, and DISC stamps `min(asked, ceiling)`:

| Principal | Ceiling | Basis TRON supplies |
|---|---|---|
| Connector, imports | `outside` | — |
| Agent (MCP) | `research` (`document` when the step cites an attached blob) | blob digest for `document` |
| Owner (CLI; web after sign-in) | `owner` | the `owner_session` record (below) |
| Kernel (spawned copies, rights records) | the label of the input it derives from | — |

An agent can never stamp `owner`. For owner writes, DISC needs the basis to be a record in an earlier sealed batch: TRON writes an `owner_session` record when an `OwnerSession` opens (CLI login), and its payload hash is the basis of that session's owner writes. Not built yet: the item store's basis is still the newest record in the ledger, whatever it is, so it proves nothing about a session (FT-1510). This replaces the DISC stand-in until the signed approval envelope exists (pre-reset: owner label "only with a signed card"; the key and signature come with stage 2 sign-in).

### 5.3 Stored on every record, used per field

- Every ledger record already carries its label in the header; nothing new is stored in payloads.
- The projection keeps, per item, the label of the write that last set each field (`Item.prov: BTreeMap<field, u8>`) and the label of each link; `get view=full` shows them; `find` can filter on them.
- **No guard; a reason instead (F-015 #5).** There are no protected fields: agents may change any field, as a person would. A change by anyone but the owner to anything the owner last set (a field; the item's own state: kind, parent, open or closed, voided, all set when the owner creates it; a link the owner made, when it is removed or changed; adding a new link is free) must carry a short `reason`, recorded with the change; without one it is refused `not_permitted` by the kernel rule `KR-001` (CLU). Provenance is recorded on every field and shown in history; it informs and never blocks. (This replaces the earlier guard on "fact" fields and `FieldSpec.guard`.) Readings are never overwritten anyway (append-only).
- Kind change and `extra` keep each moved field's label. Imports with a confidence (F-008) keep `outside` until confirmed; a confirm by the owner restamps `owner`, by an agent (≥ 0.9) `research`.

## 6. Proofs plan (F-014 #2: kernel only, never blocking)

| Target | Tool | Properties | When |
|---|---|---|---|
| DISC (existing `disc/kani`) | Kani | header and seal round trip and canonical decode; chain tamper detected; append leaves input alone; replay = append. **Add:** a refused `append_in_place` restores the state byte for byte; `sver` is the stream's version + 1 or refused; stamped label = `min(label, ceiling)`; `owner` needs a sealed basis | nightly (exists) |
| TRON commit core | Kani | K-1 factors the decision under the lock into a pure, std-only `tron::core::decide(state, batch, expect, verdicts) -> Decision` over small types (no serde, no maps over 4 entries) so Kani can run it. **All or nothing:** a refusal leaves the state unchanged; success adds every effect and exactly one seal. **Versions:** success ⇒ every read version equals the live one or only merge-safe changes intervened. **Idempotency:** same key and digest ⇒ the first receipt, no append; same key, other digest ⇒ refused. **Rules:** refused ⇔ some seed violates after and not before (verdicts symbolic). **Rights:** with any symbolic verdicts, owner cancel of an existing item is accepted. **Stamp:** every stamped label ≤ the ceiling; no guarded field drops label. **Fingerprint:** the seal carries the fingerprint of the set that judged it | nightly |
| Rules layer | proptest (dev-dependency only) | registration order of packs does not change verdicts or fingerprint; adding a pack never turns a refusal into an accept; **seeded check = full check** (every rule run on every item of the after-state, the literal evaluator) on random worlds of ≤ 30 items and batches of ≤ 8 ops; net effect: reordering independent ops does not change the verdict; old violations never block; rights hold under random packs | `ci` at 64 cases; nightly at 10,000 |
| DISC append | Verus | append's chain, `seq` and rollback | later (after K-4; a pilot first) |

**Written proof (F-028).** The DISC tamper claim is covered twice: Kani lemmas for the parts that need no hash (`crates/disc/kani/disc_kani.rs`, nightly) and a written induction proof for the rest, with the hash as the one assumption: `docs/proofs/chain-tamper.md`.

Kani and the long proptest run join `nightly.yml`; failures open or update a `nightly` issue and never block a merge (F-001). Everything outside the kernel gets normal tests. Mutation testing (`cargo-mutants`, already nightly) adds `flynnos-tron` and `clu`.

## 7. Work packages

Each is one PR with its own tests. WP-1 (#45/#46) must merge first, since TRON builds on its registry and numbering.

**K-1 `flynnos-tron`, the single writer (#62).** After WP-1; runs **∥ WP-2** (#47). Absorbs #42 (repin to S.A.W. #564; drop the per-writer `Batches` state now that `prepare` gets `earlier`). Split `ItemStore` into `ItemReader`/`ItemWriter` with `Stamp`; move `flynnos-mws` and `interim.rs` into TRON; `Principal` with roles and channels; plugin `OpSpec` caps; commit path of §2.5 with the rules hooks wired to an empty `RuleSet`; `flynnos-mcp` and `gridd` switched over; online `export` path stubbed to the existing archive writer; `tron::core::decide` factored out. *Accept:* the whole `flynnos-mcp` and moved conformance test suites pass unchanged; the `one_writer` test fails if a write call is added in `flynnos-mcp`; a plan by an agent of an owner-only op is `not_permitted`; an op on an unregistered kind is `not_supported`; idempotency survives a restart; `flynnos-mws` is gone.

**K-2 rules layer (#63).** After K-1's types land (the `clu` crate can start ∥ K-1 and wire in once K-1 merges). `Rule`, `Watch`, `Look`, evaluator with seeding and new-violations-only, primitives `Acyclic`/`AtMostOne`/`Unique`, fingerprint into the seal, `Shadow` mode, refusal rendering (§3.4), rules listed in `@rules` for the MCP. *Accept:* with a test pack holding TK-001, TK-002 and AS-001 over `TestSchema` kinds: closing an epic with an open child is refused `illegal_state` at the close step, and closing both in one plan passes; setting `waiting` and `waiting_on` in two ops of one plan passes, `waiting` alone is refused at `/ops/0/set/waiting_on`; the concurrent unlink case of §3.3 is refused under the lock, not as `conflict`; a pre-existing violation does not block a subject edit; the seal's `rules` equals the set's fingerprint; the proptest properties of §6 pass at 64 cases; an agent's plain `update` of a field the owner set (the `update set answer` case of §2.4) is refused `not_permitted` unless it carries a reason (`KR-001`, F-015 #5: no field is protected), and principal-aware rules let a pack refuse an end state only the owner may produce.

*As built (PR for #63):* crate `clu`; TRON runs it at plan (`Tron::plan`; the engine's `validate_batch`) and under the writer lock (`ItemWriter::commit_with`, verdicts through `core::decide`; the engine journal's `commit_atomic`). The after state is a delta over the live view (`rec::after_delta`: only the items, children and backlinks the batch changes), so judging costs grow with the batch, not the ledger. A check that panics is written to the service log, on an old record too. Points the spec left open, resolved in the build:
- **F-015 #5 replaces the `update set answer` acceptance.** There are no protected fields: an agent's plain update of any field passes. The kernel rule `KR-001` (a *change* rule, judged per changed field without the after state) refuses a change by a non-owner to a field whose value the owner set unless the op carries a `reason` (an engine step: `args.reason`); the reason is recorded with the change and shown in MCP history with the writer's role. Any field means any (F-021 #3, any part of a ticket): the item's own state counts as the pseudo-fields `kind`, `parent`, `closed` (close and reopen) and `voided`, and creating an item sets all four (so an agent closing a ticket the owner created needs a reason); removing a link the owner made (also how a link is changed) needs one too, while adding a new link does not. Principal-aware *state* rules (`Look::role`) remain available to packs that want owner-only end states.
- **Who set a field** is read from the engine record of the write that last changed it (`"role"` in the interim journal blob, written by TRON only), a stand-in for K-3's per-field labels.
- **Status groups** until WP-4 declares them per kind: voided or closed with a cancel resolution (`wont_do`, `duplicate`, …) is canceled; any other close or status `done` is done; a status starting `waiting` is waiting.
- **Re-check under the lock always runs** (not only when the head moved); the result is the same by determinism, and the after-state delta is built only when a state rule is seeded.
- **A check that panics** refuses with `internal_error` whatever it said before the batch (UNKNOWN = refuse).
- **Cancel:** `Tron::cancel_ops` builds the close ops (`wont_do`); by default an epic's open descendants stay open and are listed, with an option to close them in the same batch (F-015 #3). It is interim until SENTRY: its close ops pin versions, a claim blocks them, and rules judge them normally; the owner's always-works cancel (a SENTRY right, no version, breaks claims, judged report-only with `Gate::Rights`) is K-3; the hook is `clu::Gate::for_batch`. A voided target is a no-op.
- **Not yet moved:** the kernel primitives `Acyclic`/`AtMostOne`/`Unique` and WP-2's cycle and cardinality checks stay in `flynnos_items::rec::check_live` (already new-violations-only, run under the lock); moving them into CLU is a follow-up. The MCP rules list tool is a follow-up too (`RuleSet::describe` provides the data).

**K-3 SENTRY and provenance stamps (#64).** After K-1; ∥ K-2 (rights tests use the `DenyAll` pack, so they need K-2's types: start on K-1, finish after K-2). Cancel and export per §4 with ballast; cancel targets at registration; `OwnerSession` and the `owner_session` record; ceilings per principal; per-field labels in the projection, which replace KR-001's stand-in (the role in each write's engine record). *Accept:* the tests of §4.3; an agent update of an owner-set `due` without a reason is refused `not_permitted` (KR-001) and passes with one, an agent status change the agent set passes; an MCP request asking for `owner` is stamped `research` or lower; replay of the ledger gives the same per-field labels.

**K-4 kernel proofs (#65).** After K-1 and K-2 (the K-3 rights harness after K-3). The Kani harnesses of §6 for DISC additions and `tron::core::decide`; the nightly proptest run; mutants on the new crates. *Accept:* the harnesses run in `nightly.yml` with pinned Kani and report into a `nightly` issue; each harness has a planted-bug branch run once (a skipped seal, a dropped version check, a rule allowed to pass a rights cancel) that Kani catches.

**Order against the ticket waves.**

```
WP-1 (#45) ─┬─ WP-2 links ──────────┐
            └─ K-1 TRON ─┬─ K-2 ────┼─ Wave C: WP-4 tickets, WP-5 assets, WP-6 projects, WP-8a
                         └─ K-3 ────┘        (plugins register through TRON with their packs)
                         K-4 ∥ Wave C (nightly only)
WP-12 (#56): when S.A.W. ships plan/invoke_safe, a change inside TRON only.
```

Wave C starts when WP-2 **and** K-1, K-2 are merged, so tickets and assets register their checks as rule packs from the first commit instead of in `Schema::validate`. K-3 may finish ∥ Wave C (its per-field labels need no plugin change; there is no field guard, F-015 #5). WP-2's own checks (cycles, cardinality) are written as kernel primitives in K-2 and called from WP-2's pack, so WP-2 lands its checks in `Schema`/plan first and K-2 moves them; that move is K-2's job.

## 8. Questions for the owner (yes/no)

No external AI has been asked about these yet (each needs that round before the owner decides); where the pre-reset LASER review covered the same point, its position is given.

1. **Only you hold the rights.** Cancel-that-always-works is yours (CLI now, the web view after sign-in); an agent's cancel is an ordinary close that rules can refuse. **Claude: yes.** It is what "SENTRY" means, and it stops an agent from using cancel to get around a rule.
2. **Your cancel beats an agent's claim and needs no version.** It ends the agent's claim; the agent finds out on its next write. **Claude: yes.** Otherwise a stuck agent could block your cancel.
3. **Canceling an epic leaves its open children alone** and lists them, rather than canceling them too. **Claude: yes.** A cancel that quietly changes twelve other tickets is a surprise; a "cancel children too" option can come later.
4. **Add "add a comment" as a third right.** Comments only append and can't make data inconsistent. **Claude: yes.** The pre-reset rights list had "can always add a note" too.
5. ~~**Agents can't change facts you set**~~ **Answered differently (F-015 #5):** no field is protected; an agent may change any field, but changing one the owner set needs a short reason, recorded with the change (CLU's `KR-001`).
6. **Owner-level stamps only come from the local CLI and, later, the signed-in web view, never from an AI agent's MCP connection,** even one claiming to be you. **Claude: yes.** Agent identity is self-asserted until stage 2 (F-007), so it can't prove it's you.
7. **A new rule only stops new breakage:** records that already break it are not frozen, and old history is never re-judged. **Claude: yes.** All four external LASER reviewers agreed rules gate new writes only and replay never re-judges.

Not asked, because they are already decided: rules only tighten, cancel and export can't be blocked (F-014 #1); the proof scope (F-014 #2); one engine shared with S.A.W. (F-003); the merge-safe allowance (F-012 #2).
