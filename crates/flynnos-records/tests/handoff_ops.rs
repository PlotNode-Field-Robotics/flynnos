//! Taking a work order, retaking it, and giving it back (FT-1913). Every
//! value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::ids::display;
use flynnos_items::plan::parse_id;
use flynnos_items::store::CounterRng;
use flynnos_tron::{Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const MINUTE: i64 = 60_000;

fn boot() -> (Tron<MemStore>, Arc<ManualClock>) {
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    let clock = Arc::new(ManualClock::new(1_796_558_400_000));
    let t = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    (t, clock)
}

fn first() -> Principal {
    Principal::mcp("claude", "s-1")
}

fn second() -> Principal {
    Principal::mcp("claude", "s-2")
}

fn key() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("k-handoff-{:06}", N.fetch_add(1, Ordering::Relaxed))
}

/// Plan then apply: the new ids, or the problems as text.
fn run(t: &Tron<MemStore>, who: &Principal, ops: Value) -> Result<Vec<String>, String> {
    let p = t.plan(who, &ops, None).map_err(|r| {
        r.problems
            .iter()
            .map(|p| format!("{} {} {}", p.code, p.path, p.message))
            .collect::<Vec<_>>()
            .join(" | ")
    })?;
    match t.apply(who, p.n, &key()) {
        Ok(Done::Applied(a)) => Ok(a.committed.created.iter().map(|c| display(c.0)).collect()),
        other => Err(format!("{other:?}")),
    }
}

fn ok(t: &Tron<MemStore>, who: &Principal, ops: Value) -> Vec<String> {
    run(t, who, ops.clone()).unwrap_or_else(|e| panic!("refused {ops}: {e}"))
}

fn refused(t: &Tron<MemStore>, who: &Principal, ops: Value, needle: &str) {
    let e = run(t, who, ops.clone()).expect_err(&format!("accepted: {ops}"));
    assert!(e.contains(needle), "{needle:?} not in: {e}");
}

fn num(t: &Tron<MemStore>, id: &str) -> u64 {
    parse_id(&**t.reader().schema(), id).unwrap()
}

fn field(t: &Tron<MemStore>, id: &str, name: &str) -> Value {
    let n = num(t, id);
    t.reader()
        .read(|v, _| v.items[&n].fields.get(name).cloned())
        .unwrap_or(Value::Null)
}

/// A ticket and a two-line work order on it: (ticket, order).
fn order(t: &Tron<MemStore>) -> (String, String) {
    let ticket = ok(
        t,
        &first(),
        json!([{"op":"create","kind":"task","fields":{"subject":"synthetic job"}}]),
    )[0]
    .clone();
    let h = ok(
        t,
        &first(),
        json!([{"op":"create","kind":"handoff","fields":{"objective":"Index the recall step",
            "remaining":["the index","the test"],"receiver":"any","item":ticket}}]),
    )[0]
    .clone();
    (ticket, h)
}

fn accept(id: &str) -> Value {
    json!([{"op":"accept_handoff","id":id}])
}

#[test]
fn accept_records_what_was_understood() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    for bad in [json!(""), json!("x".repeat(301)), json!(1)] {
        refused(
            &t,
            &first(),
            json!([{"op":"accept_handoff","id":h,"understood":bad}]),
            "/understood",
        );
    }
    ok(
        &t,
        &first(),
        json!([{"op":"accept_handoff","id":h,"understood":"the index and its test"}]),
    );
    assert_eq!(field(&t, &h, "state"), json!("accepted"));
    assert_eq!(field(&t, &h, "accepted_by"), json!("s-1"));
    assert_eq!(field(&t, &h, "understood"), json!("the index and its test"));
    // the session that has it does not take it again
    refused(&t, &first(), accept(&h), "illegal_state");
}

#[test]
#[allow(clippy::result_large_err)] // the kernel's own error type
fn a_work_order_is_retaken_only_once_the_old_claim_is_gone() {
    let (t, clock) = boot();
    let (ticket, h) = order(&t);
    ok(
        &t,
        &first(),
        json!([{"op":"accept_handoff","id":h,"understood":"the index"}]),
    );
    let claim = |who: &Principal| t.claim(who, &[num(&t, &ticket)], MINUTE, None, &key());
    assert!(matches!(claim(&first()), Ok(Done::Applied(_))));
    refused(&t, &second(), accept(&h), "holds a live claim");
    assert_eq!(field(&t, &h, "accepted_by"), json!("s-1"));

    // the lease lapses: the new session takes the order, then the claim
    clock.advance(MINUTE + 1);
    ok(&t, &second(), accept(&h));
    assert_eq!(field(&t, &h, "accepted_by"), json!("s-2"));
    // what the old session understood does not stand for the new one
    assert_eq!(field(&t, &h, "understood"), Value::Null);
    assert!(matches!(claim(&second()), Ok(Done::Applied(_))));
    // and now it is the old one that must wait
    refused(&t, &first(), accept(&h), "holds a live claim");
}

#[test]
fn a_released_claim_frees_the_order_and_a_plain_handoff_is_never_retaken() {
    let (t, _) = boot();
    let (ticket, h) = order(&t);
    ok(&t, &first(), accept(&h));
    let Ok(Done::Applied(g)) = t.claim(&first(), &[num(&t, &ticket)], MINUTE, None, &key()) else {
        panic!("claim");
    };
    refused(&t, &second(), accept(&h), "holds a live claim");
    t.release(&first(), g.claim, Some(&g.token), None, &key())
        .unwrap();
    ok(
        &t,
        &second(),
        json!([{"op":"accept_handoff","id":h,"understood":"the rest"}]),
    );
    assert_eq!(field(&t, &h, "understood"), json!("the rest"));

    let plain = ok(
        &t,
        &first(),
        json!([{"op":"create","kind":"handoff","fields":{"objective":"carry on",
            "remaining":["x"],"receiver":"any"}}]),
    )[0]
    .clone();
    ok(&t, &first(), accept(&plain));
    refused(&t, &second(), accept(&plain), "illegal_state");
}

#[test]
fn return_work_answers_every_line_and_says_why_one_was_not_met() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    let back = |lines: Value| json!([{"op":"return_work","id":h,"result":"partial","lines":lines}]);
    let met = |n: u64| json!({"n":n,"met":true});
    refused(
        &t,
        &first(),
        back(json!([met(1), met(2)])),
        "only an accepted handoff",
    );
    ok(&t, &first(), accept(&h));
    for (lines, needle) in [
        (json!([met(1)]), "missing: 2"),
        (json!([]), "missing: 1, 2"),
        (json!([met(1), {"n":2,"met":false}]), "why is required"),
        (
            json!([met(1), {"n":2,"met":false,"why":" "}]),
            "why is required",
        ),
        (json!([met(1), met(2), met(2)]), "answered twice"),
        (json!([met(1), met(2), met(3)]), "there is no line 3"),
        (
            json!([met(1), {"n":2,"met":true,"how":"seen"}]),
            "/lines/1/how",
        ),
        (json!([met(1), {"met":true}]), "/lines/1/n"),
        (json!([met(1), "done"]), "/lines/1"),
    ] {
        refused(&t, &first(), back(lines), needle);
    }
    refused(
        &t,
        &first(),
        json!([{"op":"return_work","id":h,"result":"mostly","lines":[met(1), met(2)]}]),
        "/result",
    );
    assert_eq!(field(&t, &h, "state"), json!("accepted"));

    ok(
        &t,
        &first(),
        back(json!([
            {"n":1,"met":true,"ref":"PR#1"},
            {"n":2,"met":false,"how":"said","why":"needs a choice"}
        ])),
    );
    assert_eq!(field(&t, &h, "state"), json!("returned"));
    assert_eq!(field(&t, &h, "result"), json!("partial"));
    assert_eq!(
        field(&t, &h, "returned"),
        json!([
            {"n":1,"met":true,"ref":"PR#1","how":"said"},
            {"n":2,"met":false,"how":"said","why":"needs a choice"}
        ])
    );
    // returned work is neither returned again nor retaken
    refused(&t, &first(), back(json!([met(1), met(2)])), "illegal_state");
    refused(&t, &second(), accept(&h), "illegal_state");
}
