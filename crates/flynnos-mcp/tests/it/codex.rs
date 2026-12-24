//! The Codex over MCP: files as attachments (new versions, pruning past the
//! last 5 of a large file), search and brief through `get` and `brief`.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    dir: PathBuf,
    clock: Arc<ManualClock>,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn plugins() -> Plugins {
    let mut b = Plugins::builder();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.build()
}

fn boot(tag: &str) -> T {
    boot_with(tag, plugins())
}

fn boot_with(tag: &str, plugins: Plugins) -> T {
    let dir = std::env::temp_dir().join(format!("fmcodex-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("root")).unwrap();
    std::fs::create_dir_all(dir.join("outside")).unwrap();
    let clock = Arc::new(ManualClock::new(1_800_000_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_uploads(
        Uploads::new(
            dir.join("blobs"),
            &[dir.join("root")],
            None,
            flynnos_mcp::blobs::DEFAULT_QUOTA,
        )
        .unwrap(),
    );
    T { core, dir, clock }
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "a".into(),
            session: "a-s".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

impl T {
    fn call(&self, name: &str, args: Value) -> (Value, bool, rmcp::model::CallToolResult) {
        self.call_as(name, args, &who())
    }
    fn call_as(
        &self,
        name: &str,
        args: Value,
        w: &Ident,
    ) -> (Value, bool, rmcp::model::CallToolResult) {
        let r = self.core.call(name, args.as_object().cloned(), w);
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        (sc, r.is_error.unwrap_or(false), r)
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (sc, err, _) = self.call(name, args);
        assert!(!err, "{name} failed: {sc}");
        sc
    }
    fn apply(&self, ops: Value, key: &str) -> Value {
        let p = self.ok("plan", json!({"ops": ops}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        )
    }
}

/// `n` megabytes of one repeated byte, as an upload.
fn upload_big(t: &T, byte: u8, key: &str, name: &str) -> String {
    let data = vec![byte; 1 << 20];
    let b64 = b64(&data);
    let r = t.ok(
        "upload",
        json!({"files": [{"base64": b64, "filename": name}], "idempotency_key": key}),
    );
    r["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
}

fn b64(d: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(d.len() / 3 * 4 + 4);
    for c in d.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                o.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                o.push('=');
            }
        }
    }
    o
}

fn get(t: &T, id: &str, view: &str) -> Value {
    let r = t.ok("get", json!({"ids": [id], "view": view}));
    r["items"][0].clone()
}

#[test]
fn an_article_and_its_files_in_one_atomic_apply() {
    let t = boot("one");
    let blob = upload_big(&t, 1, "key-up-000001", "manual.pdf");
    let r = t.apply(
        json!([
            {"op":"create","kind":"article","as":"$a","fields":{"title":"EG4 manual","tags":["manual"],
              "claims":[{"text":"hold 5 s","mark":"source-says","source":"p. 42"}]}},
            {"op":"attach","id":"$a","blob":blob,"filename":"manual.pdf","caption":"rev 2.1"}
        ]),
        "key-apply-000001",
    );
    assert!(r.to_string().contains("CDX-1"), "{r}");
    let it = get(&t, "CDX-1", "full");
    // FT-1050: one list of files per item, the attachment rows
    assert_eq!(it["attachments"][0]["filename"], "manual.pdf", "{it}");
    assert_eq!(it["attachments"][0]["caption"], "rev 2.1");
    assert!(it["attachments"][0].get("versions").is_none(), "{it}");
    assert!(
        it.get("computed").and_then(|c| c.get("files")).is_none(),
        "{it}"
    );
    // the file is not waiting any more, and search finds it by name
    let l = get(&t, "@codex", "full");
    assert_eq!(l["fields"]["needs"]["waiting_count"], 0, "{l}");
    let s = get(&t, "@codex/search/manual.pdf has:file", "full");
    assert_eq!(s["fields"]["hits"][0]["id"], "CDX-1", "{s}");
}

#[test]
fn an_uploaded_file_waits_until_it_has_an_article() {
    let t = boot("wait");
    upload_big(&t, 2, "key-up-000002", "loose.bin");
    let l = get(&t, "@codex", "full");
    assert_eq!(l["fields"]["needs"]["waiting_count"], 1, "{l}");
    let b = t.ok("brief", json!({}));
    assert_eq!(b["codex"]["waiting_files"], 1, "{b}");
}

#[test]
fn the_same_name_again_is_a_new_version_and_prune_keeps_the_last_five_of_a_large_file() {
    let t = boot("prune");
    t.apply(
        json!([{"op":"create","kind":"article","fields":{"title":"Firmware"}}]),
        "key-apply-000010",
    );
    for i in 0..7u8 {
        let blob = upload_big(&t, 10 + i, &format!("key-up-0001{i:02}"), "fw.bin");
        t.apply(
            json!([{"op":"attach","id":"CDX-1","blob":blob,"filename":"fw.bin"}]),
            &format!("key-apply-0001{i:02}"),
        );
    }
    let f = get(&t, "CDX-1", "full")["attachments"][0].clone();
    assert_eq!(f["versions"], 7, "{f}");
    assert_eq!(f["prunable"].as_array().unwrap().len(), 2, "{f}");
    // the current one is the newest upload
    let newest = f["lk"].as_str().unwrap().to_owned();
    t.apply(
        json!([{"op":"prune_files","id":"CDX-1"}]),
        "key-apply-000200",
    );
    let f = get(&t, "CDX-1", "full")["attachments"][0].clone();
    assert_eq!(f["versions"], 5, "{f}");
    assert!(f.get("prunable").is_none());
    assert_eq!(f["lk"], newest.as_str());
    // nothing left to prune: not a refusal, the op answers no_change and
    // the rest of the plan still runs (FT-1064)
    let (sc, err, _) = t.call("plan", json!({"ops":[{"op":"prune_files","id":"CDX-1"}]}));
    assert!(!err, "{sc}");
    assert!(sc.to_string().contains("no_change"), "{sc}");
    // the claim's keys sent flat get one pointer to the claim shape
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops":[{"op":"add_claim","id":"CDX-1","text":"Holds 5 quarts",
            "mark":"source-says","source":"manual"}]}),
    );
    assert!(err, "{sc}");
    let probs = sc["error"]["problems"].as_array().unwrap();
    assert_eq!(probs.len(), 1, "{sc}");
    assert_eq!(probs[0]["path"], "/ops/0/claim", "{sc}");
    let fix = probs[0]["fix"].as_str().unwrap();
    assert!(fix.contains("\"claim\":{"), "{sc}");
    assert!(fix.contains("Holds 5 quarts"), "{sc}");
    // a flat field on update points inside set
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops":[{"op":"update","id":"CDX-1","expected_version":"v:1","status":"doing"}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("put it inside set"), "{sc}");
}

#[test]
fn an_agent_cannot_pin_so_the_brief_has_no_pinned_section() {
    let t = boot("brief");
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops": [{"op":"create","kind":"article","fields":{"title":"Flynn's preferences",
            "body":"Plain words.","pinned":true}}]}),
    );
    assert!(err && sc.to_string().contains("CDX-002"), "{sc}");
    let b = t.ok("brief", json!({}));
    assert!(b.get("codex").is_none(), "{b}");
}

#[test]
fn a_failing_attach_leaves_no_article_and_extracts_follow_their_file() {
    let t = boot("atomic");
    let ghost = format!("blob:sha256:{}", "e".repeat(64));
    let count = |t: &T| get(t, "@codex", "full")["fields"]["count"].clone();
    let before = count(&t);
    let p = t.call(
        "plan",
        json!({"ops": [
            {"op":"create","kind":"article","as":"$a","fields":{"title":"Never saved"}},
            {"op":"attach","id":"$a","blob":ghost,"filename":"x.bin"}]}),
    );
    if !p.1 {
        let (sc, err, _) = t.call(
            "apply",
            json!({"plan_id": p.0["plan_id"], "idempotency_key": "key-apply-000301"}),
        );
        assert!(err, "{sc}");
    }
    assert_eq!(count(&t), before);
    // an extract is searchable while its file is attached
    let blob = upload_big(&t, 3, "key-up-000303", "m.pdf");
    t.apply(
        json!([
            {"op":"create","kind":"article","as":"$a","fields":{"title":"Manual",
              "extracted":[{"blob":blob,"text":"bootloader recovery"}]}},
            {"op":"attach","id":"$a","blob":blob,"filename":"m.pdf"}]),
        "key-apply-000302",
    );
    let s = get(&t, "@codex/search/bootloader", "full");
    assert_eq!(s["fields"]["count"], 1, "{s}");
}

/// FT-953: a search snippet starts at a word, not inside one.
#[test]
fn a_snippet_starts_at_a_word() {
    let t = boot("snip953");
    let body = format!("{}needle here", "alphabetical ".repeat(10));
    t.apply(
        json!([{"op":"create","kind":"article","fields":{"title":"Words","body":body}}]),
        "key-apply-snip953",
    );
    let s = get(&t, "@codex/search/needle", "full");
    let snip = s["fields"]["hits"][0]["snippet"].as_str().unwrap();
    assert!(
        snip.starts_with("alphabetical") || snip.starts_with("needle"),
        "{snip}"
    );
}

/// FT-942: version rows say when in the home zone too, beside `at`.
#[test]
fn version_rows_carry_t_local() {
    let t = boot("vtl");
    t.apply(
        json!([{"op":"create","kind":"article","fields":{"title":"Firmware"}}]),
        "key-apply-vtl001",
    );
    let r = get(&t, "@codex/versions/CDX-1", "summary");
    let row = &r["fields"]["versions"][0];
    assert!(row["at"].is_number(), "{r}");
    assert!(row["t_local"].is_string(), "{r}");
}

#[test]
fn landing_recent_rows_carry_t_local() {
    // FT-961: the landing's recent rows give the time in the home zone too
    let t = boot("rtl");
    t.apply(
        json!([{"op":"create","kind":"article","fields":{"title":"Firmware"}}]),
        "key-apply-rtl001",
    );
    let l = get(&t, "@codex", "full");
    let row = &l["fields"]["recent"][0];
    assert!(row["at"].is_number(), "{l}");
    assert!(row["t_local"].is_string(), "{l}");
}

/// FT-1072: the work view, the read apply offers after writing a page,
/// carries the article's claims (counted by mark) and why.
#[test]
fn the_work_view_of_an_article_shows_its_claims_and_why() {
    let t = boot("work");
    let claims: Vec<Value> = (0..12)
        .map(|i| json!({"text":format!("fact {i}"),"mark":if i % 3 == 0 {"tested"} else {"source-says"},"source":format!("p. {i}")}))
        .collect();
    t.apply(
        json!([{"op":"create","kind":"article","fields":{"title":"Pump notes","why":"how the pump restarts",
            "claims":claims}}]),
        "key-apply-001072",
    );
    let it = get(&t, "CDX-1", "work");
    assert_eq!(it["fields"]["why"], "how the pump restarts", "{it}");
    assert_eq!(
        it["fields"]["claims"].as_array().map(Vec::len),
        Some(10),
        "{it}"
    );
    assert_eq!(it["fields"]["claims"][0]["text"], "fact 0", "{it}");
    assert_eq!(it["claims_count"]["total"], 12, "{it}");
    assert_eq!(it["claims_count"]["by_mark"]["tested"], 4, "{it}");
    assert_eq!(
        it["claims_more"]["arguments"]["fields"],
        json!(["claims"]),
        "{it}"
    );
}

/// FT-1050: a page with files lists each file once in the work view, and
/// a byte budget cuts the file rows before the body.
#[test]
fn files_are_listed_once_and_cut_before_the_body() {
    let t = boot("files1050");
    let mut ops = vec![json!({"op":"create","kind":"article","as":"$a","fields":{
        "title":"Photos","body":"word ".repeat(300)}})];
    for i in 0..14u8 {
        let b64 = b64(&[i + 1; 64]);
        let up = t.ok(
            "upload",
            json!({"files":[{"base64":b64,"filename":format!("photo-{i}.jpg")}],
                "idempotency_key":format!("key-up-1050-{i}")}),
        );
        let blob = up["data"]["blobs"][0]["blob"].clone();
        ops.push(json!({"op":"attach","id":"$a","blob":blob,"filename":format!("photo-{i}.jpg")}));
    }
    t.apply(json!(ops), "key-apply-001050");
    let it = get(&t, "CDX-1", "work");
    assert_eq!(it["attachments"].as_array().map(Vec::len), Some(14), "{it}");
    assert!(it["computed"].get("files").is_none(), "{it}");
    // full lists them once too
    let full = get(&t, "CDX-1", "full");
    assert_eq!(
        full["attachments"].as_array().map(Vec::len),
        Some(14),
        "{full}"
    );
    assert!(full["computed"].get("files").is_none(), "{full}");
    // a budget: file rows go first, the body stays
    let r = t.ok(
        "get",
        json!({"ids":["CDX-1"],"view":"work","max_bytes":2500}),
    );
    let it = &r["items"][0];
    assert!(
        r.to_string().len() <= 2_900,
        "{} bytes: {r}",
        r.to_string().len()
    );
    assert_eq!(it["cut"]["attachments"]["total"], 14, "{r}");
    // the body is cut only once no file row is left
    if it["cut"].get("body").is_some() {
        assert_eq!(it["cut"]["attachments"]["shown"], 0, "{r}");
    }
    // with more room the whole body comes, the file rows cut
    let r = t.ok(
        "get",
        json!({"ids":["CDX-1"],"view":"work","max_bytes":4000}),
    );
    let it = &r["items"][0];
    assert_eq!(it["fields"]["body"].as_str().unwrap().len(), 1500, "{r}");
    assert!(
        it["cut"]["attachments"]["shown"].as_u64().unwrap() < 14,
        "{r}"
    );
}

/// FT-963, FT-1554: a file an item names is not waiting for an article, nor
/// is one whose attachment was removed; a loose upload is.
#[test]
fn only_loose_uploads_wait_for_an_article() {
    let t = boot("wait963");
    let up = |byte: u8, key: &str| -> String {
        let r = t.ok(
            "upload",
            json!({"files":[{"base64":b64(&[byte; 32]),"filename":"f.bin"}],"idempotency_key":key}),
        );
        r["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
    };
    let once = up(1, "key-up-963-001");
    let named = up(2, "key-up-963-002");
    up(3, "key-up-963-003");
    t.apply(
        json!([{"op":"create","kind":"article","as":"$a","fields":{"title":"Notes",
            "body":format!("the manual is {named}")}},
            {"op":"attach","id":"$a","blob":once,"filename":"f.bin"}]),
        "key-apply-963-01",
    );
    let lk = get(&t, "CDX-1", "work")["attachments"][0]["lk"].clone();
    t.apply(json!([{"op":"detach","link":lk}]), "key-apply-963-02");
    let l = get(&t, "@codex", "full");
    assert_eq!(l["fields"]["needs"]["waiting_count"], 1, "{l}");
}

/// FT-1554: what a removed page held, by attachment or by a comment, is not
/// waiting and is not offered to be put back; a file never used is, and so is
/// one only an older version of a text names.
#[test]
fn a_removed_pages_files_are_not_offered_again() {
    let t = boot("wait-voided");
    let up = |byte: u8, key: &str| -> String {
        let r = t.ok(
            "upload",
            json!({"files":[{"base64":b64(&[byte; 32]),"filename":"f.bin"}],"idempotency_key":key}),
        );
        r["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
    };
    let attached = up(1, "key-up-void-001");
    let said = up(2, "key-up-void-002");
    let older = up(3, "key-up-void-003");
    let never = up(4, "key-up-void-004");
    t.apply(
        json!([{"op":"create","kind":"article","as":"$a","fields":{"title":"Old page",
            "body":format!("the manual is {older}")}},
            {"op":"attach","id":"$a","blob":attached,"filename":"f.bin"}]),
        "key-apply-void-1",
    );
    t.apply(
        json!([{"op":"comment","id":"CDX-1","body":format!("see {said}")}]),
        "key-apply-void-said",
    );
    let v = get(&t, "CDX-1", "work")["v"].clone();
    t.apply(
        json!([{"op":"update","id":"CDX-1","expected_version":v,"set":{"body":"no file now"}}]),
        "key-apply-void-2",
    );
    let v = get(&t, "CDX-1", "work")["v"].clone();
    t.apply(
        json!([{"op":"void","id":"CDX-1","expected_version":v,"reason":"synthetic"}]),
        "key-apply-void-3",
    );
    let l = get(&t, "@codex", "full");
    let needs = &l["fields"]["needs"];
    assert_eq!(needs["waiting_count"], 2, "{l}");
    let offered = needs["waiting_files"].to_string();
    assert!(offered.contains(&never), "{l}");
    assert!(offered.contains(&older), "{l}");
    for gone in [&attached, &said] {
        assert!(!offered.contains(gone.as_str()), "{l}");
    }
}

/// FT-1554: the list says what a file was last on by when each use ended,
/// not by when an item it had left long before was removed.
#[test]
fn a_loose_file_was_on_what_it_left_last() {
    let t = boot("wait-last");
    let r = t.ok(
        "upload",
        json!({"files":[{"base64":b64(&[9; 32]),"filename":"f.bin"}],"idempotency_key":"key-up-last-001"}),
    );
    let blob = r["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    t.apply(
        json!([{"op":"create","kind":"article","as":"$a","fields":{"title":"First"}},
            {"op":"attach","id":"$a","blob":blob,"filename":"f.bin"},
            {"op":"create","kind":"article","as":"$b","fields":{"title":"Second"}},
            {"op":"attach","id":"$b","blob":blob,"filename":"f.bin"}]),
        "key-apply-last-1",
    );
    let off = |id: &str, key: &str| {
        t.clock.advance(60_000);
        let lk = get(&t, id, "work")["attachments"][0]["lk"].clone();
        t.apply(json!([{"op":"detach","link":lk}]), key);
    };
    off("CDX-1", "key-apply-last-2");
    off("CDX-2", "key-apply-last-3");
    t.clock.advance(60_000);
    let v = get(&t, "CDX-1", "work")["v"].clone();
    t.apply(
        json!([{"op":"void","id":"CDX-1","expected_version":v,"reason":"synthetic"}]),
        "key-apply-last-4",
    );
    let from = t.core.store.read(|v, _| {
        let u = flynnos_tron::interim::forget::unattached(v, 10);
        u.files[0].from.clone().unwrap()
    });
    assert_eq!(
        (from.item.as_str(), from.removed_at),
        ("CDX-2", None),
        "{blob}"
    );
}

/// FT-1554: a file taken off a person record is neither counted as waiting
/// nor offered to whoever reads `@codex`.
#[test]
fn a_file_taken_off_a_person_is_not_counted_or_offered() {
    // person records come with the full plugin set, not the Codex's alone
    let t = boot_with(
        "wait-hidden",
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
    );
    let up = |byte: u8, key: &str| -> String {
        let r = t.ok(
            "upload",
            json!({"files":[{"base64":b64(&[byte; 32]),"filename":"f.bin"}],"idempotency_key":key}),
        );
        r["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
    };
    let private = up(1, "key-up-1554-001");
    let loose = up(2, "key-up-1554-002");
    t.apply(
        json!([{"op":"create","kind":"person","as":"$p","fields":{"full_name":"Synthetic Person"}},
            {"op":"attach","id":"$p","blob":private,"filename":"f.bin"}]),
        "key-apply-1554-1",
    );
    let hex = private.strip_prefix("blob:sha256:").unwrap();
    let link = t
        .core
        .store
        .read(|v, _| v.blob_attachments(hex)[0].display());
    t.apply(json!([{"op":"detach","link":link}]), "key-apply-1554-2");
    let l = get(&t, "@codex", "full");
    let needs = &l["fields"]["needs"];
    assert_eq!(needs["waiting_count"], 1, "{l}");
    let offered = needs["waiting_files"].to_string();
    assert!(offered.contains(&loose), "{l}");
    assert!(!offered.contains(&private), "{l}");
}

/// FT-898: under a byte budget @codex cuts its lists (waiting files) and
/// keeps the usage examples whole, so they can still be sent.
#[test]
fn a_small_codex_landing_keeps_its_examples_whole() {
    let t = boot("land898");
    for i in 0..25u8 {
        t.ok(
            "upload",
            json!({"files":[{"base64":b64(&[i + 1; 40]),"filename":format!("loose-{i}.bin")}],
                "idempotency_key":format!("key-up-898-{i:03}")}),
        );
    }
    let whole = get(&t, "@codex", "summary");
    let r = t.ok("get", json!({"ids":["@codex"],"max_bytes":3000}));
    let f = &r["items"][0]["fields"];
    for k in ["search", "write", "update"] {
        assert_eq!(f[k], whole["fields"][k], "{k} cut: {r}");
    }
    let shown = f["needs"]["waiting_files"].as_array().map_or(0, Vec::len);
    assert!(shown < 20, "{r}");
    assert_eq!(f["needs"]["waiting_count"], 25, "{r}");
}

/// FT-996: a change that puts an earlier version's text back is named in
/// the version rows; the landing says how a page's text is read.
#[test]
fn a_restoring_change_is_named_in_the_version_rows() {
    let t = boot("restores");
    t.apply(
        json!([{"op":"create","kind":"article","fields":{"title":"Firmware"}}]),
        "key-apply-rs0001",
    );
    t.apply(
        json!([{"op":"update","id":"CDX-1","expected_version":"v:1","set":{"title":"Firmware notes"}}]),
        "key-apply-rs0002",
    );
    t.apply(
        json!([{"op":"update","id":"CDX-1","expected_version":"v:2","set":{"title":"Firmware"}}]),
        "key-apply-rs0003",
    );
    let r = get(&t, "@codex/versions/CDX-1", "summary");
    let rows = r["fields"]["versions"].as_array().unwrap();
    assert!(rows[1].get("restores").is_none(), "{r}");
    assert_eq!(rows[2]["restores"], "v:1", "{r}");
    let l = get(&t, "@codex", "summary");
    assert!(
        l["fields"]["read"].as_str().unwrap().contains("body"),
        "{l}"
    );
}
