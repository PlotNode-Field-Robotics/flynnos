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

/// An `update` of the card at the version it is at.
fn set(t: &Tron<MemStore>, id: &str, set: Value) -> Value {
    let n = num(t, id);
    let v = t.reader().read(|v, _| format!("v:{}", v.items[&n].version));
    json!([{"op":"update","id":id,"expected_version":v,"set":set}])
}

fn returned(id: &str) -> Value {
    json!([{"op":"return_work","id":id,"result":"done",
        "lines":[{"n":1,"met":true},{"n":2,"met":true}]}])
}

#[test]
fn only_the_session_that_holds_an_order_returns_it() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    ok(&t, &first(), accept(&h));
    refused(&t, &second(), returned(&h), "is held by s-1");
    let done = json!({"state":"returned","result":"done"});
    refused(&t, &second(), set(&t, &h, done), "is held by s-1");
    assert_eq!(field(&t, &h, "state"), json!("accepted"));
    // taken over through the existing path, it is the new one's to return
    ok(&t, &second(), accept(&h));
    refused(&t, &first(), returned(&h), "is held by s-2");
    ok(&t, &second(), returned(&h));
}

#[test]
fn a_closed_card_changes_only_by_being_reopened() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    ok(&t, &first(), set(&t, &h, json!({"state":"closed"})));
    for change in [
        json!({"state":"accepted"}),
        json!({"orders":["more"]}),
        json!({"state":"open","orders":["more"]}),
    ] {
        refused(
            &t,
            &first(),
            set(&t, &h, change),
            "a closed card does not change",
        );
    }
    ok(&t, &first(), set(&t, &h, json!({"state":"open"})));
    ok(&t, &first(), set(&t, &h, json!({"orders":["more"]})));
}

#[test]
fn the_limits_of_a_card_only_narrow() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    // a limit that was never set may be set
    ok(
        &t,
        &first(),
        set(
            &t,
            &h,
            json!({"paths":["src/a/**","src/b.rs"],"devices":["DV-1"]}),
        ),
    );
    for wider in [
        json!({"paths":["src/**"]}),
        json!({"paths":["src/a/**","src/c.rs"]}),
        json!({"paths":["src/ab.rs"]}),
        json!({"devices":["DV-1","DV-2"]}),
    ] {
        refused(&t, &first(), set(&t, &h, wider), "only ever narrow");
    }
    let n = num(&t, &h);
    let v = t.reader().read(|v, _| format!("v:{}", v.items[&n].version));
    refused(
        &t,
        &first(),
        json!([{"op":"update","id":h,"expected_version":v,"unset":["paths"]}]),
        "only ever narrow",
    );
    ok(
        &t,
        &first(),
        set(&t, &h, json!({"paths":["src/a/x.rs"],"devices":[]})),
    );
}

#[test]
fn an_agent_never_writes_confirmed() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    let line = json!({"returned":[{"n":1,"met":true,"how":"confirmed"}]});
    refused(
        &t,
        &first(),
        set(&t, &h, line.clone()),
        "only the owner confirms",
    );
    let mut fields = json!({"objective":"carry on","remaining":["x"],"receiver":"any"});
    fields["returned"] = line["returned"].clone();
    refused(
        &t,
        &first(),
        json!([{"op":"create","kind":"handoff","fields":fields}]),
        "only the owner confirms",
    );
}

#[test]
fn an_order_is_taken_and_returned_without_a_plan() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    for ops in [accept(&h), returned(&h)] {
        let r = t.apply_inline(&first(), &ops, &key());
        assert!(matches!(r, Ok(Done::Applied(_))), "{r:?}");
    }
    assert_eq!(field(&t, &h, "state"), json!("returned"));
}

/// Plan then apply, and the receipt of the write.
fn receipt(t: &Tron<MemStore>, who: &Principal, ops: Value) -> String {
    let p = t.plan(who, &ops, None).expect("plan");
    match t.apply(who, p.n, &key()) {
        Ok(Done::Applied(a)) => format!("rc-{}", a.committed.no),
        other => panic!("{other:?}"),
    }
}

#[test]
fn accepted_by_is_not_forged_by_update_for_each_or_undo() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    ok(&t, &first(), accept(&h));
    let taken = receipt(&t, &second(), accept(&h));
    let n = num(&t, &h);
    let v = t.reader().read(|v, _| format!("v:{}", v.items[&n].version));
    for forge in [
        set(&t, &h, json!({"accepted_by":"s-1"})),
        json!([{"op":"for_each","values":[h],"template":{"op":"update","id":"{value}",
            "expected_version":v,"set":{"accepted_by":"s-1"}}}]),
        json!([{"op":"undo","receipt":taken}]),
    ] {
        refused(&t, &first(), forge, "use accept_handoff");
    }
    assert_eq!(field(&t, &h, "accepted_by"), json!("s-2"));
    refused(&t, &first(), returned(&h), "is held by s-2");
}

#[test]
fn a_card_is_not_unmade_and_an_accepted_one_is_closed_by_its_holder() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    ok(&t, &first(), accept(&h));
    let v = set(&t, &h, json!({}))[0]["expected_version"].clone();
    refused(
        &t,
        &second(),
        json!([{"op":"update","id":h,"expected_version":v,"unset":["item"]}]),
        "make a new card",
    );
    let close = json!({"state":"closed"});
    refused(
        &t,
        &second(),
        set(&t, &h, close.clone()),
        "takes the card over",
    );
    ok(&t, &first(), set(&t, &h, close));
}

#[test]
fn every_field_of_a_card_is_the_issuers_or_a_steps() {
    use flynnos_items::schema::Schema;
    let issuing = [
        "item",
        "role",
        "objective",
        "model",
        "paths",
        "devices",
        "orders",
        "remaining",
        "established",
        "constraints",
        "receiver",
        "worktree",
        "branch",
    ];
    let schema = flynnos_records::RecordSchema::default();
    for f in &schema.kind("handoff").unwrap().fields {
        let name = f.name.as_str();
        assert_ne!(
            issuing.contains(&name),
            flynnos_tron::CARD_STEP_OWNED.contains(&name),
            "{name}"
        );
    }
}

#[test]
fn what_came_back_was_written_against_lines_that_stand() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    ok(&t, &first(), accept(&h));
    ok(&t, &first(), returned(&h));
    for change in [
        json!({"orders":["never asked"]}),
        json!({"remaining":["another line","and one more"]}),
        json!({"established":["never found"]}),
    ] {
        for who in [first(), second()] {
            refused(&t, &who, set(&t, &h, change.clone()), "stands as it was");
        }
    }
    ok(&t, &first(), set(&t, &h, json!({"state":"closed"})));
}

#[test]
fn a_plain_handoff_with_a_made_up_past_never_becomes_a_work_order() {
    let (t, _) = boot();
    let (ticket, _) = order(&t);
    let plain = |more: Value| {
        let mut f = json!({"objective":"Synthetic","remaining":["a line"],"receiver":"any"});
        for (k, v) in more.as_object().unwrap() {
            f[k] = v.clone();
        }
        ok(
            &t,
            &first(),
            json!([{"op":"create","kind":"handoff","fields":f}]),
        )[0]
        .clone()
    };
    // the past is there first, and the ticket comes after
    let h = plain(json!({"parent":"s-9"}));
    refused(
        &t,
        &first(),
        set(&t, &h, json!({"item":ticket})),
        "does not become a work order",
    );
    // both in one update
    let h = plain(json!({}));
    refused(
        &t,
        &first(),
        set(&t, &h, json!({"item":ticket,"result":"done"})),
        "does not become a work order",
    );
    // an untouched one may still name its ticket
    ok(&t, &first(), set(&t, &h, json!({"item":ticket})));
}

#[test]
fn regression_1180_two_updates_in_one_plan_forge_no_returned_card() {
    let (t, _) = boot();
    let (ticket, _) = order(&t);
    let back = json!({"state":"returned","accepted_by":"s-77","result":"done",
        "returned":[{"n":1,"met":true,"how":"seen"}]});
    let with_item = json!({"item":ticket});
    let plain = json!({"objective":"Synthetic","remaining":["a line"],"receiver":"any"});
    // the ticket first and the past after it, and the other way round
    for (first_set, then_set, why) in [
        (&with_item, &back, "is not written by an update"),
        (&back, &with_item, "does not become a work order"),
    ] {
        let h = ok(
            &t,
            &first(),
            json!([{"op":"create","kind":"handoff","fields":plain}]),
        )[0]
        .clone();
        let mut ops = set(&t, &h, first_set.clone());
        let second_op = set(&t, &h, then_set.clone())[0].clone();
        ops.as_array_mut().unwrap().push(second_op);
        refused(&t, &first(), ops, why);
        assert_eq!(field(&t, &h, "item"), Value::Null);
        assert_eq!(field(&t, &h, "returned"), Value::Null);
    }
    // made and then updated in the same plan, with the ticket in either op
    for (made, later) in [(&with_item, json!({})), (&json!({}), with_item.clone())] {
        let mut fields = plain.clone();
        for (k, v) in made.as_object().unwrap() {
            fields[k] = v.clone();
        }
        let mut change = back.clone();
        for (k, v) in later.as_object().unwrap() {
            change[k] = v.clone();
        }
        refused(
            &t,
            &first(),
            json!([{"op":"create","kind":"handoff","as":"$h","fields":fields},
                {"op":"update","id":"$h","set":change}]),
            "is not set by the issuer",
        );
    }
}

#[test]
fn regression_1180_a_reopened_card_that_came_back_keeps_its_lines() {
    let (t, _) = boot();
    let (_, h) = order(&t);
    ok(&t, &first(), accept(&h));
    ok(&t, &first(), returned(&h));
    ok(&t, &first(), set(&t, &h, json!({"state":"closed"})));
    ok(&t, &first(), set(&t, &h, json!({"state":"open"})));
    let change = json!({"remaining":["another line","and one more"]});
    refused(&t, &first(), set(&t, &h, change), "stands as it was");
}

#[test]
fn regression_1180_a_work_order_is_not_created_with_what_a_step_writes() {
    let (t, _) = boot();
    let (ticket, _) = order(&t);
    let with = |more: Value| {
        let mut f = json!({"objective":"Synthetic","remaining":["a line"],
            "receiver":"any","item":ticket});
        for (k, v) in more.as_object().unwrap() {
            f[k] = v.clone();
        }
        json!([{"op":"create","kind":"handoff","fields":f}])
    };
    for forged in [
        json!({"state":"returned"}),
        json!({"accepted_by":"s-77"}),
        json!({"understood":"all of it"}),
        json!({"result":"done"}),
        json!({"returned":[{"n":1,"met":true}]}),
        json!({"parent":"s-9"}),
    ] {
        refused(&t, &first(), with(forged), "is not set by the issuer");
    }
    // what the server fills, and an open state, are not forgeries
    ok(
        &t,
        &first(),
        with(json!({"parent":"s-1","cursor":1,"state":"open"})),
    );
}
