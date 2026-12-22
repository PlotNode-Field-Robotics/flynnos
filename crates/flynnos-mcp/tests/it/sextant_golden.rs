//! Golden fixtures for the sextant (Stage 2 WP-I): whole conversations driven
//! through the tool core, with the exact text of chosen steps pinned.
//!
//! A scenario is `tests/fixtures/sextant/<name>.json`:
//!
//! ```text
//! {"clock_ms": 1796472000000,
//!  "config": {"gate":"enforce","principals":[..],"exempt_agents":[..],
//!             "goal":"..","rule":"..","signed":true, ..},
//!  "restart_before": 6,                       // optional, see below
//!  "steps": [{"as":"desk-a","call":"brief","args":{..},
//!             "advance_ms":0,"golden":true,
//!             "capture":{"$s1":"/session"},   // JSON pointer into the result
//!             "error":true,                   // the call must be an error result
//!             "expect":[{"ptr":"/session","starts":"s-1-"}, ..],
//!             "keys":["marker",..], "order":["\"v\":",..],
//!             "never_in":{"ptrs":["/rules"],"strings":[".."]},
//!             "text_has":[".."]}],
//!  "checks": [{"kind":"prefix_equal",..}, {"kind":"card",..}]}
//! ```
//!
//! - `as` names the caller: `desk-a`, `desk-b`, `setup` (a principal exempt
//!   from the gate), `remote-x` (door Remote) or `portal-human` (the owner's
//!   read-only app). Every caller is a different connection.
//! - Args may use `"$name"` (a captured value) and `"$v:FT-1"` (that item's
//!   current version). `apply`, `comment`, `claim`, `release` and `upload` get
//!   an idempotency key when the step has none.
//! - The pseudo call `plan_apply` runs `plan` and then `apply` of its plan
//!   (with the same `session`) and returns the apply, or the refusal of the
//!   plan. `@resource` reads the card resource (`args.uri`).
//! - `config.records: true` registers every plugin (the record kinds too) and
//!   serves `RecordRules`. The pseudo call `owner_apply` runs `args.ops` as
//!   the owner (the interim owner proof, a test verifier) and returns
//!   `{"created":[ids]}`; no MCP caller is ever the owner.
//! - `golden:true` steps are pinned in `<name>.expected.txt`: the text blocks
//!   of the result (the ordered mirror, then the footer), joined by a newline,
//!   steps separated by `\n---\n`.
//! - `restart_before: n` runs the scenario twice, the second time with a new
//!   `Sextant` over the same op store before step n, and requires every step
//!   to give identical text.
//!
//! On a mismatch the test prints the full actual file and a line diff to the
//! log (copy it from `gh run view --log-failed`). `SEXTANT_GOLDEN_BLESS=1`
//! writes the actual files instead (for the author, never needed in CI).
//! With `GOLDEN_ACTUAL_DIR` set, every mismatching actual is also written to
//! `$GOLDEN_ACTUAL_DIR/<name>.expected.txt` (CI sets it to
//! `$RUNNER_TEMP/golden-actual` and uploads it as the artifact
//! `golden-actual-<os>` when the test job fails). To re-bless from CI without
//! stripping log timestamps:
//!
//! ```text
//! gh api repos/OWNER/REPO/actions/runs/RUN_ID/artifacts \
//!   --jq '.artifacts[] | select(.name|startswith("golden-actual")) | "\(.id) \(.name)"'
//! gh api repos/OWNER/REPO/actions/artifacts/ARTIFACT_ID/zip > golden.zip
//! unzip golden.zip -d tests/fixtures/sextant   # in a fresh dir first, then diff
//! ```
//!
//! Synthetic data only; the card key is the fixed test seed of 32 bytes of
//! `0x07`, which signs nothing real.

use disc_store_file::MemStore;
use flynnos_items::View;
use flynnos_items::canon::canonical;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::card::{CardKey, Seed, verify_value};
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::rules::{OwnerToken, Provenance, RuleRow, RuleSource, RuleStrength};
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The synthetic test seed (32 bytes of 0x07) of the signed-card fixtures.
const TEST_SEED: [u8; 32] = [0x07; 32];
const SEP: &str = "\n---\n";

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sextant")
}

/// A rule source with one owner-confirmed rule (the text comes from the
/// scenario's config, never from an item).
struct OneRule(String);

impl RuleSource for OneRule {
    fn rules(&self, _view: &View) -> Vec<RuleRow> {
        let owner = Provenance::Owner(OwnerToken::mint());
        vec![
            RuleRow::from_owner(
                &owner,
                "RL-1",
                RuleStrength::Safety,
                "all",
                &self.0,
                "F-060",
            )
            .expect("an owner rule builds"),
        ]
    }
}

/// Accepts the one synthetic owner proof the fixtures use.
struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn brief_cfg(c: &Value) -> BriefCfg {
    let mut b = BriefCfg::default().with_goal(c["goal"].as_str().unwrap_or(""));
    if let Some(g) = c["gate"].as_str() {
        b.gate = GateMode::parse(g).unwrap_or_else(|| panic!("bad gate {g}"));
    }
    let names = |k: &str| -> Vec<String> {
        c[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    b.principals = names("principals");
    b.exempt_agents = names("exempt_agents");
    if let Some(n) = c["stale_after_min"].as_u64() {
        b.stale_after_min = n as u32;
    }
    if let Some(n) = c["stale_after_events"].as_u64() {
        b.stale_after_events = n;
    }
    if let Some(n) = c["drift_quiet"].as_u64() {
        b.drift_quiet = n;
    }
    if c["signed"] != json!(false) {
        let key = CardKey::from_seed(&Seed::from_bytes(TEST_SEED)).expect("the test seed loads");
        b.card_key = Some(Arc::new(key));
    }
    if c["records"] == json!(true) {
        b.rules = Arc::new(flynnos_records::RecordRules);
    }
    if let Some(r) = c["rule"].as_str() {
        b.rules = Arc::new(OneRule(r.to_owned()));
    }
    b
}

/// One running copy of the system: ledger, sextant store, cores.
struct World {
    clock: Arc<ManualClock>,
    tron: Arc<Tron<MemStore>>,
    ops: MemOpStore,
    rng: Arc<CounterRng>,
    cfg: Value,
    tmp: PathBuf,
    core: Core<MemStore>,
    human: Core<MemStore>,
}

impl World {
    fn new(name: &str, sc: &Value) -> World {
        let clock = Arc::new(ManualClock::new(
            sc["clock_ms"].as_i64().unwrap_or(1_796_472_000_000),
        ));
        let zone = HomeZone::default();
        let z = zone.clone();
        let records = sc["config"]["records"] == json!(true);
        let plugins = if records {
            flynnos_mcp::default_plugins(&zone).expect("the plugins load")
        } else {
            flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms)))
                .expect("the tickets plugin loads")
        };
        let tron = Arc::new(
            Tron::boot(
                MemStore::new(),
                plugins,
                TronConfig {
                    owner_verifier: Some(Arc::new(Verifier)),
                    exporter: None,
                    devices: None,
                },
                clock.clone(),
                Arc::new(CounterRng::default()),
            )
            .expect("the kernel boots"),
        );
        let tmp = std::env::temp_dir().join(format!("sxgold-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("root")).unwrap();
        let ops = MemOpStore::new(clock.clone());
        let rng = Arc::new(CounterRng::default());
        let cfg = sc["config"].clone();
        let (core, human) = Self::cores(&tron, &clock, &ops, &rng, &cfg, &tmp);
        World {
            clock,
            tron,
            ops,
            rng,
            cfg,
            tmp,
            core,
            human,
        }
    }

    fn cores(
        tron: &Arc<Tron<MemStore>>,
        clock: &Arc<ManualClock>,
        ops: &MemOpStore,
        rng: &Arc<CounterRng>,
        cfg: &Value,
        tmp: &Path,
    ) -> (Core<MemStore>, Core<MemStore>) {
        let sx = Arc::new(
            Sextant::open(
                Box::new(ops.clone()),
                clock.clone(),
                rng.clone(),
                SextantConfig::default(),
            )
            .expect("the sextant opens over the op store"),
        );
        let zone = HomeZone::default();
        let core = Core::new(
            tron.clone(),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone.clone(),
            },
        )
        .with_sextant(sx)
        .with_brief_cfg(brief_cfg(cfg))
        .with_uploads(
            Uploads::new(
                tmp.join("blobs"),
                &[tmp.join("root")],
                None,
                flynnos_mcp::blobs::DEFAULT_QUOTA,
            )
            .expect("the upload store opens"),
        );
        // the owner's read-only app (PORTAL)
        let human = core.for_client(Config {
            read_only: true,
            human: true,
            default_actor: Some(Actor {
                agent: flynnos_auth::client::HUMAN_NAME.into(),
                session: "portal-conn".into(),
            }),
            time_zone: zone,
        });
        (core, human)
    }

    /// A new `Sextant` and new cores over the same op store and ledger.
    fn restart(&mut self) {
        let (core, human) = Self::cores(
            &self.tron,
            &self.clock,
            &self.ops,
            &self.rng,
            &self.cfg,
            &self.tmp,
        );
        self.core = core;
        self.human = human;
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

fn ident(name: &str) -> Ident {
    let (agent, door) = match name {
        "portal-human" => (flynnos_auth::client::HUMAN_NAME.to_owned(), Door::Local),
        n if n.starts_with("remote-") => (n.to_owned(), Door::Remote),
        n => (n.to_owned(), Door::Local),
    };
    Ident {
        actor: Some(Actor {
            session: format!("{name}-conn"),
            agent,
        }),
        door,
        scopes: None,
    }
}

/// What one step returned.
#[derive(Clone, Debug)]
struct Out {
    texts: Vec<String>,
    sc: Value,
    is_error: bool,
}

impl Out {
    fn text(&self) -> String {
        self.texts.join("\n")
    }
}

fn out_of(r: &rmcp::model::CallToolResult) -> Out {
    let texts = serde_json::to_value(&r.content)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["text"].as_str().unwrap_or("").to_owned())
        .collect();
    Out {
        texts,
        sc: r.structured_content.clone().unwrap_or(Value::Null),
        is_error: r.is_error.unwrap_or(false),
    }
}

fn call(w: &World, as_: &str, name: &str, args: &Value) -> Out {
    let who = ident(as_);
    let core = if as_ == "portal-human" {
        &w.human
    } else {
        &w.core
    };
    out_of(&core.call(name, args.as_object().cloned(), &who))
}

/// Replace `$name` strings by captured values and `$v:ID` by the item's
/// current version.
fn subst(w: &World, v: &Value, caps: &BTreeMap<String, Value>) -> Value {
    match v {
        Value::String(s) => {
            if let Some(id) = s.strip_prefix("$v:") {
                let g = call(w, "setup", "get", &json!({"ids":[id]}));
                return g.sc["items"][0]["v"].clone();
            }
            if let Some(c) = caps.get(s) {
                return c.clone();
            }
            // a capture inside a longer string (a resource uri)
            let mut t = s.clone();
            for (k, c) in caps {
                if let Some(c) = c.as_str() {
                    t = t.replace(k.as_str(), c);
                }
            }
            Value::String(t)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| subst(w, x, caps)).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (k.clone(), subst(w, x, caps)))
                .collect(),
        ),
        _ => v.clone(),
    }
}

fn run_step(w: &World, i: usize, step: &Value, args: Value) -> Out {
    let as_ = step["as"].as_str().expect("a step needs `as`");
    let name = step["call"].as_str().expect("a step needs `call`");
    let keyed = |mut a: Value| {
        if a.get("idempotency_key").is_none() {
            a["idempotency_key"] = json!(format!("k-gold-{i:03}"));
        }
        a
    };
    match name {
        "plan_apply" => {
            let p = call(w, as_, "plan", &args);
            if p.is_error {
                return p;
            }
            let mut a =
                json!({"plan_id": p.sc["plan_id"], "idempotency_key": format!("k-gold-{i:03}")});
            if let Some(s) = args.get("session") {
                a["session"] = s.clone();
            }
            call(w, as_, "apply", &a)
        }
        "@resource" => {
            let uri = args["uri"].as_str().expect("@resource needs args.uri");
            let core = if as_ == "portal-human" {
                &w.human
            } else {
                &w.core
            };
            match core.read_card(uri, &ident(as_)) {
                Ok(text) => Out {
                    sc: serde_json::from_str(&text).unwrap_or(Value::Null),
                    texts: vec![text],
                    is_error: false,
                },
                Err(_) => Out {
                    texts: vec![],
                    sc: Value::Null,
                    is_error: true,
                },
            }
        }
        "owner_apply" => {
            let cli = Principal::cli("owner-cli", "cli-1");
            let proof = OwnerProof {
                key_id: "owner-key".into(),
                signed: b"cli-1".to_vec(),
                signature: b"ok".to_vec(),
            };
            let who = w.tron.owner(&cli, &proof).expect("a valid owner proof");
            let key = format!("k-gold-{i:03}");
            let done = w
                .tron
                .plan(&who, &args["ops"], None)
                .map_err(|r| format!("{:?}", r.problems))
                .and_then(|p| w.tron.apply(&who, p.n, &key).map_err(|e| format!("{e:?}")));
            let (sc, is_error) = match done {
                Ok(Done::Applied(a)) => (
                    json!({"created": a.committed.created.iter()
                        .map(|c| flynnos_items::ids::display(c.0)).collect::<Vec<_>>()}),
                    false,
                ),
                Ok(_) => (json!({"error": "not applied"}), true),
                Err(e) => (json!({"error": e}), true),
            };
            Out {
                texts: Vec::new(),
                sc,
                is_error,
            }
        }
        "apply" | "comment" | "claim" | "release" | "upload" => call(w, as_, name, &keyed(args)),
        _ => call(w, as_, name, &args),
    }
}

/// The footer shape of spec 9, without a regex crate:
/// `DISC:<n> · session:<n|none> · retractions:<n> · safe:<yes|partial|no>...`
fn footer_ok(f: &str) -> bool {
    fn digits(s: &str) -> Option<&str> {
        let n = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        (n > 0).then(|| &s[n..])
    }
    let Some(r) = f.strip_prefix("DISC:").and_then(digits) else {
        return false;
    };
    let Some(r) = r.strip_prefix(" · session:") else {
        return false;
    };
    let r = match r.strip_prefix("none") {
        Some(rest) => rest,
        None => match digits(r) {
            Some(rest) => rest,
            None => return false,
        },
    };
    let Some(r) = r
        .strip_prefix(" · retractions:")
        .and_then(digits)
        .and_then(|r| r.strip_prefix(" · safe:"))
    else {
        return false;
    };
    ["yes", "partial", "no"].iter().any(|s| r.starts_with(s))
}

fn obj_subset(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::Object(h), Value::Object(w)) => w
            .iter()
            .all(|(k, x)| h.get(k).is_some_and(|y| obj_subset(y, x))),
        _ => have == want,
    }
}

fn expect_one(
    e: &Value,
    out: &Out,
    w: &World,
    caps: &BTreeMap<String, Value>,
    bad: &mut Vec<String>,
) {
    let ptr = e["ptr"].as_str().unwrap_or("");
    let got = out.sc.pointer(ptr);
    let mut fail = |why: String| bad.push(format!("expect {e}: {why} (got {got:?})"));
    if let Some(want) = e.get("eq") {
        let want = subst(w, want, caps);
        if got != Some(&want) {
            fail(format!("not equal to {want}"));
        }
    }
    if e["absent"] == json!(true) && got.is_some() {
        fail("should be absent".into());
    }
    if e["exists"] == json!(true) && got.is_none() {
        fail("should exist".into());
    }
    if let Some(n) = e["len"].as_u64() {
        let len = match got {
            Some(Value::Array(a)) => Some(a.len()),
            Some(Value::Object(m)) => Some(m.len()),
            _ => None,
        };
        if len != Some(n as usize) {
            fail(format!("length is not {n}"));
        }
    }
    if e["nonempty"] == json!(true) && !matches!(got, Some(Value::Array(a)) if !a.is_empty()) {
        fail("should be a non-empty list".into());
    }
    if let Some(want) = e.get("has") {
        let want = subst(w, want, caps);
        let ok = got
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|x| obj_subset(x, &want)));
        if !ok {
            fail(format!("no row matches {want}"));
        }
    }
    if let Some(s) = e["contains"].as_str() {
        let s = subst(w, &json!(s), caps);
        let s = s.as_str().unwrap_or("");
        let ok = match got {
            Some(Value::String(t)) => t.contains(s),
            Some(Value::Array(a)) => a.iter().any(|x| x.as_str() == Some(s)),
            _ => false,
        };
        if !ok {
            fail(format!("does not contain {s:?}"));
        }
    }
    if let Some(s) = e["starts"].as_str()
        && !got
            .and_then(Value::as_str)
            .is_some_and(|t| t.starts_with(s))
    {
        fail(format!("does not start with {s:?}"));
    }
    if let Some(n) = e["gt"].as_u64()
        && !got.and_then(Value::as_u64).is_some_and(|x| x > n)
    {
        fail(format!("not greater than {n}"));
    }
}

fn check_step(
    i: usize,
    step: &Value,
    out: &Out,
    w: &World,
    caps: &BTreeMap<String, Value>,
    bad: &mut Vec<String>,
) {
    let mut here = Vec::new();
    // the error flag must say what happened
    let want_err = step["error"] == json!(true);
    if out.is_error != want_err {
        here.push(format!(
            "is_error is {} but the step says {want_err}: {}",
            out.is_error, out.sc
        ));
    }
    // every result of every tool ends with a footer block (spec 9)
    match out.texts.last() {
        _ if step["call"] == "@resource" || step["call"] == "owner_apply" => {}
        Some(f) if footer_ok(f) => {}
        other => here.push(format!("the last block is not a footer: {other:?}")),
    }
    for e in step["expect"].as_array().into_iter().flatten() {
        expect_one(e, out, w, caps, &mut here);
    }
    for k in step["keys"].as_array().into_iter().flatten() {
        let k = k.as_str().unwrap_or("");
        if out.sc.get(k).is_none() {
            here.push(format!("top-level key {k:?} is missing"));
        }
    }
    if let Some(order) = step["order"].as_array() {
        let text = out.texts.first().cloned().unwrap_or_default();
        let mut at = 0;
        for k in order.iter().filter_map(Value::as_str) {
            match text[at..].find(k) {
                Some(n) => at += n + k.len(),
                None => {
                    here.push(format!("{k} missing or out of order in the text"));
                    break;
                }
            }
        }
    }
    if let Some(n) = step.get("never_in") {
        let strings: Vec<&str> = n["strings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for p in n["ptrs"].as_array().into_iter().flatten() {
            let p = p.as_str().unwrap_or("");
            let Some(v) = out.sc.pointer(p) else {
                here.push(format!("never_in: {p} is missing"));
                continue;
            };
            let text = v.to_string();
            for s in &strings {
                if text.contains(s) {
                    here.push(format!("{s:?} reached {p}"));
                }
            }
        }
    }
    for s in step["text_has"].as_array().into_iter().flatten() {
        let s = s.as_str().unwrap_or("");
        if !out.text().contains(s) {
            here.push(format!("the text lacks {s:?}"));
        }
    }
    bad.extend(here.into_iter().map(|h| format!("step {i}: {h}")));
}

/// Run every step; the outputs and the problems found.
fn run(name: &str, sc: &Value, restart_before: Option<usize>) -> (Vec<Out>, Vec<String>) {
    let mut w = World::new(name, sc);
    let mut caps: BTreeMap<String, Value> = BTreeMap::new();
    let mut outs = Vec::new();
    let mut bad = Vec::new();
    for (i, step) in sc["steps"].as_array().expect("steps").iter().enumerate() {
        if restart_before == Some(i) {
            w.restart();
        }
        if let Some(ms) = step["advance_ms"].as_i64() {
            w.clock.advance(ms);
        }
        let args = subst(&w, &step["args"], &caps);
        let out = run_step(&w, i, step, args);
        if let Some(c) = step["capture"].as_object() {
            for (k, p) in c {
                let p = p.as_str().unwrap_or("");
                match out.sc.pointer(p) {
                    Some(v) => {
                        caps.insert(k.clone(), v.clone());
                    }
                    None => bad.push(format!("step {i}: cannot capture {k} from {p}")),
                }
            }
        }
        check_step(i, step, &out, &w, &caps, &mut bad);
        outs.push(out);
    }
    (outs, bad)
}

fn check_scenario(sc: &Value, outs: &[Out], bad: &mut Vec<String>) {
    let at = |v: &Value, k: &str| v[k].as_u64().unwrap_or(u64::MAX) as usize;
    for c in sc["checks"].as_array().into_iter().flatten() {
        match c["kind"].as_str().unwrap_or("") {
            // the text is byte-identical up to a marker (the cache prefix)
            "prefix_equal" => {
                let until = c["until"].as_str().unwrap_or("");
                let a = outs[at(c, "a")].texts[0].clone();
                let b = outs[at(c, "b")].texts[0].clone();
                match (a.find(until), b.find(until)) {
                    (Some(x), Some(y)) if x > 0 && a[..x] == b[..y] => {}
                    other => bad.push(format!("prefix_equal {c}: {other:?}")),
                }
            }
            "card" => card_check(c, outs, bad),
            k => bad.push(format!("unknown check kind {k:?}")),
        }
    }
}

/// G13: size, signature, tamper, and the same card from `get @card` and the
/// resource.
fn card_check(c: &Value, outs: &[Out], bad: &mut Vec<String>) {
    let at = |k: &str| c[k].as_u64().unwrap_or(u64::MAX) as usize;
    let key = CardKey::from_seed(&Seed::from_bytes(TEST_SEED)).unwrap();
    let pk = &key.public_key()[..];
    let card = outs[at("brief")].sc["card"].clone();
    let size = canonical(&card).len();
    if size > 2048 {
        bad.push(format!("the card is {size} bytes (max 2048)"));
    }
    if verify_value(&card, pk).is_err() {
        bad.push("the card does not verify with the test public key".into());
    }
    if card["kid"] != json!(key.kid()) {
        bad.push(format!("kid {} is not {}", card["kid"], key.kid()));
    }
    // one flipped byte fails: a changed field, and a changed signature
    let mut t = card.clone();
    t["marker"] = json!("m:99999");
    if verify_value(&t, pk).is_ok() {
        bad.push("a changed marker still verifies".into());
    }
    let mut t = card.clone();
    let sig = t["sig"].as_str().unwrap_or("").to_owned();
    let mut b: Vec<u8> = sig.into_bytes();
    b[0] = if b[0] == b'A' { b'B' } else { b'A' };
    t["sig"] = json!(String::from_utf8(b).unwrap());
    if verify_value(&t, pk).is_ok() {
        bad.push("a flipped signature byte still verifies".into());
    }
    let get = &outs[at("get")].sc["items"][0]["fields"];
    let res = &outs[at("resource")].sc;
    if get != res || get["card"].is_null() {
        bad.push(format!("get @card and the resource differ:\n{get}\n{res}"));
    }
    if get["pubkey"] != json!(key.public_key_b64()) {
        bad.push("get @card names another public key".into());
    }
}

/// A line diff (longest common subsequence). Long one-line JSON is cut at
/// each `,"` first so the diff points at the key that moved.
fn diff(want: &str, got: &str) -> String {
    let cut = |s: &str| -> Vec<String> {
        s.replace(",\"", ",\n\"")
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let (a, b) = (cut(want), cut(got));
    let mut l = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            l[i][j] = if a[i] == b[j] {
                l[i + 1][j + 1] + 1
            } else {
                l[i + 1][j].max(l[i][j + 1])
            };
        }
    }
    let mut out = String::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || l[i][j + 1] >= l[i + 1][j]) {
            out.push_str(&format!("+ {}\n", b[j]));
            j += 1;
        } else {
            out.push_str(&format!("- {}\n", a[i]));
            i += 1;
        }
    }
    out
}

/// In a brief's text, replace the value of the top-level `"model"` key (a
/// few KB of prose that changes with every ticket-kind edit) by a fixed
/// placeholder built from the response's own `model_v`. `model_v` stays in the
/// golden, so a model change is a one-line diff. Any other text is returned
/// untouched.
fn mask_model(text: &str) -> String {
    if !text.starts_with("{\"v\":\"brief/") {
        return text.to_owned();
    }
    let Some(v_at) = text.find("\"model_v\":\"") else {
        return text.to_owned();
    };
    let v_start = v_at + "\"model_v\":\"".len();
    let Some(v_len) = text[v_start..].find('"') else {
        return text.to_owned();
    };
    let model_v = &text[v_start..v_start + v_len];
    let key = "\"model\":\"";
    let after_v = v_start + v_len + 1;
    // the model key follows model_v directly in the stable block
    let Some(rest) = text[after_v..]
        .strip_prefix(',')
        .and_then(|r| r.strip_prefix(key))
    else {
        return text.to_owned();
    };
    let body_start = text.len() - rest.len();
    // find the closing quote, skipping escapes
    let mut esc = false;
    let mut end = None;
    for (i, c) in rest.char_indices() {
        match (esc, c) {
            (true, _) => esc = false,
            (false, '\\') => esc = true,
            (false, '"') => {
                end = Some(i);
                break;
            }
            _ => {}
        }
    }
    let Some(end) = end else {
        return text.to_owned();
    };
    format!(
        "{}<model {model_v}>\"{}",
        &text[..body_start],
        &text[body_start + end + 1..]
    )
}

fn golden_text(sc: &Value, outs: &[Out]) -> Option<String> {
    let parts: Vec<String> = sc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .zip(outs)
        .filter(|(s, _)| s["golden"] == json!(true))
        .map(|(_, o)| {
            // a block may hold a prose line and then the brief (a refusal
            // that embeds its briefing), so mask line by line
            o.text()
                .split('\n')
                .map(mask_model)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(SEP))
}

fn golden(name: &str) {
    let path = dir().join(format!("{name}.json"));
    let sc: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let (outs, mut bad) = run(name, &sc, None);
    check_scenario(&sc, &outs, &mut bad);
    // a restart changes nothing the callers can see
    if let Some(n) = sc["restart_before"].as_u64() {
        let (again, more) = run(name, &sc, Some(n as usize));
        bad.extend(more.into_iter().map(|m| format!("after restart: {m}")));
        for (i, (a, b)) in outs.iter().zip(&again).enumerate() {
            if a.texts != b.texts {
                bad.push(format!(
                    "step {i} differs after a restart before step {n}:\n{}",
                    diff(&a.text(), &b.text())
                ));
            }
        }
    }
    let expected_path = dir().join(format!("{name}.expected.txt"));
    if let Some(actual) = golden_text(&sc, &outs) {
        if std::env::var_os("SEXTANT_GOLDEN_BLESS").is_some() {
            std::fs::write(&expected_path, format!("{actual}\n")).unwrap();
        } else {
            let want = std::fs::read_to_string(&expected_path).unwrap_or_default();
            let want = want.strip_suffix('\n').unwrap_or(&want);
            if want != actual {
                if let Some(d) = std::env::var_os("GOLDEN_ACTUAL_DIR") {
                    let d = std::path::PathBuf::from(d);
                    std::fs::create_dir_all(&d).unwrap();
                    std::fs::write(
                        d.join(format!("{name}.expected.txt")),
                        format!("{actual}\n"),
                    )
                    .unwrap();
                }
                eprintln!(
                    "=== ACTUAL {name}.expected.txt (copy everything between the markers) ===\n{actual}\n=== END {name}.expected.txt ==="
                );
                bad.push(format!(
                    "{name}.expected.txt differs from the actual text.\nfirst difference at byte {}.\ndiff (- expected, + actual):\n{}",
                    want.bytes()
                        .zip(actual.bytes())
                        .position(|(x, y)| x != y)
                        .unwrap_or(want.len().min(actual.len())),
                    diff(want, &actual)
                ));
            }
        }
    } else if expected_path.exists() {
        bad.push(format!("{name}.expected.txt exists but no step is golden"));
    }
    assert!(bad.is_empty(), "{name}:\n{}", bad.join("\n"));
}

macro_rules! scenarios {
    ($($test:ident => $file:literal),+ $(,)?) => {
        $( #[test] fn $test() { golden($file); } )+
        const LISTED: &[&str] = &[$($file),+];
    };
}

scenarios! {
    g01_cold_start => "cold_start",
    g02_two_chats_one_account => "two_chats_one_account",
    g03_retraction_informational => "retraction_informational",
    g04_retraction_safety_gate => "retraction_safety_gate",
    g05_own_write_no_retraction => "own_write_no_retraction",
    g06_drift => "drift",
    g06_drift_quiet => "drift_quiet",
    g07_forgotten_orient => "forgotten_orient",
    g08_stale_orient_enforce => "stale_orient",
    g08_stale_orient_warn => "stale_orient_warn",
    g09_omission_needs_flynn => "omission_needs_flynn",
    g10_injection => "injection",
    g11_compat_v1 => "compat_v1",
    g12_cache_prefix => "cache_prefix",
    g13_card => "card",
    g14_footer_everywhere => "footer_everywhere",
    g15_recovery_by_principal => "recovery_by_principal",
    g16_restart_replay => "restart_replay",
    g17_rules_served => "rules_served",
    g18_you_rows => "you_rows",
    g19_decisions_since_records => "decisions_since_records",
    g20_card_checkpoint => "card_checkpoint",
    g21_injection_records => "injection_records",
    g22_rules_outside_budget => "rules_outside_budget",
}

/// A fixture file nobody runs is a lost scenario (R7).
#[test]
fn every_fixture_has_a_test() {
    let mut have: Vec<String> = std::fs::read_dir(dir())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".json").map(str::to_owned))
        .collect();
    have.sort();
    let mut listed: Vec<String> = LISTED.iter().map(|s| (*s).to_owned()).collect();
    listed.sort();
    assert_eq!(have, listed);
}

/// The harness itself: the footer matcher and the diff.
#[test]
fn the_footer_matcher_and_the_diff_work() {
    assert!(footer_ok("DISC:12 · session:3 · retractions:0 · safe:yes"));
    assert!(footer_ok(
        "DISC:12 · session:none · retractions:0 · safe:no · call brief"
    ));
    assert!(!footer_ok("DISC:x · session:3 · retractions:0 · safe:yes"));
    assert!(!footer_ok(
        "DISC:1 · session:3 · retractions:0 · safe:maybe"
    ));
    assert!(!footer_ok("hello"));
    let d = diff("{\"a\":1,\"b\":2}", "{\"a\":1,\"b\":3}");
    assert!(d.contains("- \"b\":2}") && d.contains("+ \"b\":3}"), "{d}");
    let _ = Map::new();
}

#[test]
fn the_model_text_is_masked_by_its_version() {
    let t = "{\"v\":\"brief/2\",\"model_v\":\"mv-0123abcd\",\"model\":\"a \\\"q\\\" b\",\"rules_v\":\"r-1\"}";
    assert_eq!(
        mask_model(t),
        "{\"v\":\"brief/2\",\"model_v\":\"mv-0123abcd\",\"model\":\"<model mv-0123abcd>\",\"rules_v\":\"r-1\"}"
    );
    // no model key (a since-brief), or not a brief: untouched
    let n = "{\"v\":\"brief/2\",\"model_v\":\"mv-1\",\"rules_v\":\"r\"}";
    assert_eq!(mask_model(n), n);
    assert_eq!(mask_model("DISC:1"), "DISC:1");
}
