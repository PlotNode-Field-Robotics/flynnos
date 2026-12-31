//! The work-order, orders, checklist, `known`, `applies_to` and drawn-status
//! fields (FT-1913): all optional, so what was written without them still
//! validates and replays. Every value is synthetic.

use disc_store_file::{MemStore, StoreError};
use flynnos_items::ManualClock;
use flynnos_items::ids::display;
use flynnos_items::plan::parse_id;
use flynnos_items::store::CounterRng;
use flynnos_tron::{Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A store that outlives the kernel, to boot a second one on.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<MemStore>>);

impl disc::Store for Shared {
    type Error = StoreError;
    fn append_batch(&mut self, r: &[Vec<u8>]) -> Result<(), StoreError> {
        self.0.lock().unwrap().append_batch(r)
    }
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.lock().unwrap().read(seq)
    }
    fn len(&self) -> Result<u64, StoreError> {
        self.0.lock().unwrap().len()
    }
    fn sync(&mut self) -> Result<(), StoreError> {
        self.0.lock().unwrap().sync()
    }
}

fn plugins() -> Plugins {
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    b.build()
}

fn boot_on(s: Shared) -> Tron<Shared> {
    Tron::boot(
        s,
        plugins(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_558_400_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn boot() -> Tron<Shared> {
    boot_on(Shared::default())
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

fn key() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("k-fields-{:06}", N.fetch_add(1, Ordering::Relaxed))
}

/// Plan then apply: the new ids, or the problems as text.
fn run(t: &Tron<Shared>, ops: Value) -> Result<Vec<String>, String> {
    let p = t.plan(&agent(), &ops, None).map_err(|r| {
        r.problems
            .iter()
            .map(|p| format!("{} {} {}", p.code, p.path, p.message))
            .collect::<Vec<_>>()
            .join(" | ")
    })?;
    match t.apply(&agent(), p.n, &key()) {
        Ok(Done::Applied(a)) => Ok(a.committed.created.iter().map(|c| display(c.0)).collect()),
        other => Err(format!("{other:?}")),
    }
}

fn ok(t: &Tron<Shared>, ops: Value) -> Vec<String> {
    run(t, ops).unwrap_or_else(|e| panic!("refused: {e}"))
}

fn refused(t: &Tron<Shared>, ops: Value, needle: &str) {
    let e = run(t, ops.clone()).expect_err(&format!("accepted: {ops}"));
    assert!(e.contains(needle), "{needle:?} not in: {e}");
}

fn create(kind: &str, fields: Value) -> Value {
    json!([{"op":"create","kind":kind,"fields":fields}])
}

fn with(mut base: Value, more: Value) -> Value {
    let more = more.as_object().unwrap().clone();
    base.as_object_mut().unwrap().extend(more);
    base
}

fn item<T>(t: &Tron<Shared>, id: &str, f: impl Fn(&flynnos_items::model::ItemState) -> T) -> T {
    let n = parse_id(&**t.reader().schema(), id).unwrap();
    t.reader().read(|v, _| f(&v.items[&n]))
}

fn field(t: &Tron<Shared>, id: &str, name: &str) -> Value {
    item(t, id, |it| {
        it.fields.get(name).cloned().unwrap_or(Value::Null)
    })
}

fn update(t: &Tron<Shared>, id: &str, set: Value, unset: Value) -> Value {
    let v = item(t, id, |it| format!("v:{}", it.version));
    json!([{"op":"update","id":id,"expected_version":v,"set":set,"unset":unset}])
}

fn handoff() -> Value {
    json!({"objective":"Index the recall step","remaining":["the index","the test"],"receiver":"any"})
}

#[test]
fn what_was_written_without_the_new_fields_still_validates_and_replays() {
    let store = Shared::default();
    let t = boot_on(store.clone());
    let ids = [
        ok(&t, create("handoff", handoff())),
        ok(
            &t,
            create("status_update", json!({"title":"Shed","body":"- panel in"})),
        ),
        ok(
            &t,
            create(
                "build",
                json!({"subject":"Importer","acceptance":[{"text":"reads a file","done":false}]}),
            ),
        ),
    ]
    .concat();
    let before: Vec<_> = ids
        .iter()
        .map(|id| item(&t, id, |it| (it.version, it.fields.clone())))
        .collect();
    drop(t);
    let t = boot_on(store);
    let after: Vec<_> = ids
        .iter()
        .map(|id| item(&t, id, |it| (it.version, it.fields.clone())))
        .collect();
    assert_eq!(before, after);
    // and each still takes an ordinary update
    ok(&t, update(&t, &ids[0], json!({"branch":"work"}), json!([])));
    ok(
        &t,
        update(&t, &ids[1], json!({"title":"Shed wired"}), json!([])),
    );
    ok(
        &t,
        update(
            &t,
            &ids[2],
            json!({"acceptance":[{"text":"reads a file","done":true}]}),
            json!([]),
        ),
    );
}

#[test]
fn a_work_order_takes_its_fields_within_their_limits() {
    let t = boot();
    let ticket = ok(&t, create("task", json!({"subject":"synthetic job"})))[0].clone();
    let full = with(
        handoff(),
        json!({"item":ticket,"role":"builder","model":"a-model",
            "paths":["src/lib.rs","src/recall/**"],"devices":["DV-1"],"parent":"s-1",
            "orders":["one step only"],"understood":"the index and its test",
            "result":"partial","state":"returned",
            "returned":[{"n":1,"met":true,"how":"seen","ref":"PR#1"},
                        {"n":2,"met":false,"why":"needs a choice"}]}),
    );
    // one call, no plan: a work order stands alone. An agent issues one with
    // nothing a step writes; a person on the Portal can set every field.
    let person = Principal::web_human("flynn", "portal:s-1");
    let r = t.apply_inline(&person, &create("handoff", full.clone()), &key());
    assert!(matches!(r, Ok(Done::Applied(_))), "{r:?}");
    for state in ["open", "accepted", "expired", "returned", "closed"] {
        ok(
            &t,
            create("handoff", with(handoff(), json!({"state":state}))),
        );
    }
    let many = |n: usize| vec!["x"; n];
    let long = |n: usize| "x".repeat(n);
    for (bad, at) in [
        (json!({"item":"AS-1"}), "/item"),
        (json!({"role":long(41)}), "/role"),
        (json!({"model":long(81)}), "/model"),
        (json!({"paths":many(21)}), "/paths"),
        (json!({"paths":[long(201)]}), "/paths"),
        (json!({"paths":["src/*.rs"]}), "/paths/0"),
        (json!({"paths":["src/**/a"]}), "/paths/0"),
        (json!({"paths":["/**"]}), "/paths/0"),
        (json!({"paths":["/etc/hosts"]}), "/paths/0"),
        (json!({"paths":["~/notes"]}), "/paths/0"),
        (json!({"paths":["C:/x"]}), "/paths/0"),
        (json!({"paths":["../x"]}), "/paths/0"),
        (json!({"paths":["src/../../x"]}), "/paths/0"),
        (json!({"paths":["src/../**"]}), "/paths/0"),
        (json!({"paths":["src\\..\\x"]}), "/paths/0"),
        (json!({"devices":many(11)}), "/devices"),
        (json!({"devices":[long(41)]}), "/devices"),
        (json!({"parent":long(49)}), "/parent"),
        (json!({"orders":many(6)}), "/orders"),
        (json!({"orders":[long(201)]}), "/orders"),
        (json!({"understood":long(301)}), "/understood"),
        (json!({"result":"mostly"}), "/result"),
        (json!({"state":"gone"}), "/state"),
        (
            json!({"returned":vec![json!({"n":1,"met":true}); 31]}),
            "/returned",
        ),
        (json!({"returned":[{"n":0,"met":true}]}), "/returned/0/n"),
        (json!({"returned":[{"n":31,"met":true}]}), "/returned/0/n"),
        // the handoff has two lines
        (json!({"returned":[{"n":3,"met":true}]}), "/returned/0/n"),
        (
            json!({"returned":[{"n":1,"met":true},{"n":1,"met":true}]}),
            "/returned/1/n",
        ),
        (json!({"returned":[{"met":true}]}), "/returned/0/n"),
        (json!({"returned":[{"n":1}]}), "/returned/0/met"),
        (
            json!({"returned":[{"n":1,"met":true,"how":"guessed"}]}),
            "/returned/0/how",
        ),
        (json!({"returned":[{"n":1,"met":false}]}), "/returned/0/why"),
        (
            json!({"returned":[{"n":1,"met":false,"why":" "}]}),
            "/returned/0/why",
        ),
    ] {
        refused(&t, create("handoff", with(handoff(), bad)), at);
    }
}

#[test]
fn returned_lines_are_held_to_what_remains_on_an_update_too() {
    let t = boot();
    let h = ok(&t, create("handoff", handoff()))[0].clone();
    let answer = json!({"returned":[{"n":2,"met":true}]});
    ok(&t, update(&t, &h, answer, json!([])));
    refused(
        &t,
        update(&t, &h, json!({"returned":[{"n":3,"met":true}]}), json!([])),
        "/returned/0/n",
    );
    // nor may the lines shrink from under an answer
    refused(
        &t,
        update(&t, &h, json!({"remaining":["the index"]}), json!([])),
        "/returned/0/n",
    );
}

#[test]
fn orders_applies_to_and_known_are_checked() {
    let t = boot();
    ok(
        &t,
        create(
            "epic",
            json!({"subject":"Push","orders":["no ticket per finding"]}),
        ),
    );
    refused(
        &t,
        create("epic", json!({"subject":"Push","orders":vec!["x";6]})),
        "/orders",
    );
    refused(
        &t,
        create("epic", json!({"subject":"Push","orders":["x".repeat(201)]})),
        "/orders",
    );

    ok(
        &t,
        create(
            "task",
            json!({"subject":"a","known":{"how":"seen","ref":"PR#1"}}),
        ),
    );
    ok(
        &t,
        create("bug", json!({"subject":"b","known":{"how":"said"}})),
    );
    for bad in [
        json!({"ref":"PR#1"}),
        json!({"how":"guessed"}),
        json!({"how":"said","ref":"x".repeat(201)}),
        json!({"how":"said","by":"x"}),
        json!("said"),
    ] {
        refused(
            &t,
            create("task", json!({"subject":"c","known":bad})),
            "/known",
        );
    }

    let rule = |code: &str, applies: Value| {
        create(
            "rule",
            json!({"code":code,"group":"S","text":"Check before closing","strength":"must",
                "scope":"all","decisions":["F-001"],"applies_to":applies}),
        )
    };
    ok(&t, create("decision", json!({"title":"a choice"})));
    ok(
        &t,
        rule(
            "RULE-S-90",
            json!(["op:close+kind:build", "field:words_label", "tag:power"]),
        ),
    );
    for bad in [
        json!(["close"]),
        json!(["op:"]),
        json!(["verb:close"]),
        json!(["op:close+"]),
        json!(["op:close kind:build"]),
        json!(vec!["x:y"; 11]),
        json!([format!("tag:{}", "x".repeat(80))]),
    ] {
        refused(&t, rule("RULE-S-91", bad), "/applies_to");
    }
}

#[test]
fn a_checklist_line_may_say_how_it_is_checked() {
    let t = boot();
    let build = |line: Value| create("build", json!({"subject":"b","acceptance":[line]}));
    for check in ["merged", "live", "ci_green:5", "kora_quiet:disk_full:7"] {
        ok(
            &t,
            build(
                json!({"text":"t","done":false,"check":check,"due":"2026-12-08",
                "how":"ran","ref":"PR#1"}),
            ),
        );
    }
    for (bad, at) in [
        (json!({"check":"soon"}), "/check"),
        (json!({"check":"ci_green"}), "/check"),
        (json!({"check":"ci_green:0"}), "/check"),
        (json!({"check":"ci_green:1000"}), "/check"),
        (json!({"check":"kora_quiet:7"}), "/check"),
        (json!({"check":"kora_quiet::7"}), "/check"),
        (json!({"due":"next week"}), "/due"),
        (json!({"due":"2026-12-08T09:00Z"}), "/due"),
        (json!({"how":"guessed"}), "/how"),
        (json!({"ref":""}), "/ref"),
        (json!({"ref":"x".repeat(201)}), "/ref"),
        (json!({"by":"x"}), "/acceptance/0"),
    ] {
        refused(&t, build(with(json!({"text":"t","done":false}), bad)), at);
    }
}

#[test]
fn a_status_update_may_be_a_range_and_a_judgement() {
    let t = boot();
    let su = |fields: Value| create("status_update", with(json!({"title":"Day"}), fields));
    let drawn = ok(
        &t,
        su(json!({"from_m":10,"to_m":20,"judgement":"on course"})),
    )[0]
    .clone();
    assert_eq!(field(&t, &drawn, "body"), Value::Null);
    let r = t.apply_inline(&agent(), &su(json!({"from_m":20,"to_m":30})), &key());
    assert!(matches!(r, Ok(Done::Applied(_))), "{r:?}");
    let typed = ok(&t, su(json!({"body":"- done","from_m":1,"to_m":2})))[0].clone();

    let missing = "body is required for kind status_update";
    refused(&t, su(json!({})), missing);
    refused(&t, su(json!({"from_m":1})), missing);
    refused(&t, su(json!({"to_m":1})), missing);
    refused(&t, su(json!({"judgement":"fine"})), missing);
    refused(&t, su(json!({"from_m":5,"to_m":4})), "/to_m");
    refused(&t, su(json!({"from_m":-1,"to_m":4})), "/from_m");
    refused(
        &t,
        su(json!({"body":"b","judgement":"x".repeat(601)})),
        "/judgement",
    );
    refused(&t, su(json!({"body":" ","from_m":1,"to_m":2})), "/body");

    // an update names only what changes
    ok(
        &t,
        update(&t, &drawn, json!({"title":"Day one"}), json!([])),
    );
    ok(
        &t,
        update(&t, &typed, json!({"title":"Day two"}), json!([])),
    );
    // a range cannot be dropped from an update with no body
    refused(&t, update(&t, &drawn, json!({}), json!(["to_m"])), missing);
    ok(&t, update(&t, &typed, json!({}), json!(["to_m"])));
}
