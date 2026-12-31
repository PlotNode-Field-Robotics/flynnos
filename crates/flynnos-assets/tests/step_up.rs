//! FT-466: in the Review stack a fresh Portal passkey counts as the owner
//! for confirming an asset, whatever its assessment (AS-002 lets the owner);
//! a Portal session without one stays a person and is refused below 0.9.
//! Every value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::store::CounterRng;
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

/// A passkey short id (`Passkey.id`).
const CRED: &str = "pk-0001";

fn boot() -> Tron<MemStore> {
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_558_400_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn run(t: &Tron<MemStore>, who: &Principal, ops: Value, key: &str) -> u64 {
    let p = t.plan(who, &ops, None).unwrap_or_else(|r| panic!("{r:?}"));
    match t.apply(who, p.n, key).unwrap() {
        Done::Applied(a) => a.committed.no,
        other => panic!("{other:?}"),
    }
}

/// An unconfirmed asset an agent imported and assessed at 0.5; its id.
fn guessed(t: &Tron<MemStore>) -> String {
    let agent = Principal::mcp("claude", "s1");
    // a connector imports it, so the agent may assess it (AS-011)
    run(
        t,
        &Principal::connector("ha-import", "c1"),
        json!([{"op":"import_asset","source":"eero","external_id":"cl-1","fields":{"name":"Test phone","type":"phone"}}]),
        "k-import-1",
    );
    let id = t.reader().read(|v, _| {
        v.items
            .values()
            .find(|i| i.kind == "asset")
            .map(|i| flynnos_items::ids::display(i.id))
            .unwrap()
    });
    run(
        t,
        &agent,
        json!([{"op":"assess","id":id,"confidence":0.5,"reason":"a guess from the name"}]),
        "k-assess-1",
    );
    id
}

fn confirm_state(t: &Tron<MemStore>, id: &str) -> Value {
    let n = flynnos_items::plan::parse_id(&**t.reader().schema(), id).unwrap();
    t.reader()
        .read(|v, _| v.items[&n].fields["confirm"].clone())
}

#[test]
fn a_person_on_the_portal_without_a_step_up_cannot_confirm_a_guess() {
    let t = boot();
    let id = guessed(&t);
    let person = Principal::web_human("flynn", "portal:s-1");
    let r = t
        .plan(&person, &json!([{"op":"confirm","id":id}]), None)
        .unwrap_err();
    assert!(format!("{:?}", r.problems).contains("AS-002"), "{r:?}");
    assert_eq!(confirm_state(&t, &id), json!("unconfirmed"));
}

#[test]
fn a_fresh_passkey_confirms_a_guess_as_the_owner_on_the_web() {
    let t = boot();
    let id = guessed(&t);
    let me = Principal::web_owner("flynn", "portal:s-1", CRED);
    let rc = run(
        &t,
        &me,
        json!([{"op":"confirm","id":id,"expected_version":shown(&t, &id),"reason":"Seen it myself"}]),
        "k-confirm-1",
    );
    assert_eq!(confirm_state(&t, &id), json!("confirmed"));
    let blob = t.reader().read(|v, _| v.journal[&rc].blob.clone());
    assert_eq!(blob["role"], "owner");
    assert_eq!(blob["channel"], "web");
    assert_eq!(blob["passkey"], CRED);
    // the same principal cannot do the other asset things an owner may:
    // edit the asset, ignore it, or assess it
    for ops in [
        json!([{"op":"update","id":id,"expected_version":"v:9","set":{"name":"x"}}]),
        json!([{"op":"ignore","id":id,"reason":"no"}]),
        json!([{"op":"assess","id":id,"confidence":1.0,"reason":"x"}]),
    ] {
        let r = t.plan(&me, &ops, None).unwrap_err();
        assert_eq!(r.problems[0].code, "not_permitted", "{ops}: {r:?}");
    }
}

/// FT-2012: an agent's serial waits for the passkey; a later agent change
/// makes it wait again; a confirm of an older version is refused.
#[test]
fn an_agents_serial_waits_for_the_owner_and_again_after_a_change() {
    let t = boot();
    let agent = Principal::mcp("claude", "s1");
    let me = Principal::web_owner("flynn", "portal:s-1", CRED);
    run(
        &t,
        &agent,
        json!([{"op":"create","kind":"asset","fields":{"name":"Synthetic drill","serial":"SYNTH-SERIAL-1"}}]),
        "k-add-1",
    );
    let waits = |t: &Tron<MemStore>| {
        t.reader().read(|v, _| {
            let it = v.items.values().find(|i| i.kind == "asset").unwrap();
            (
                flynnos_assets::computed::waits_for_owner(v, it),
                flynnos_assets::computed::unchecked(v, it),
                format!("v:{}", it.version),
            )
        })
    };
    let (waiting, unchecked, v1) = waits(&t);
    assert!(waiting);
    assert_eq!(unchecked, vec!["serial"]);
    // nobody but the owner records a check
    let r = t
        .plan(
            &agent,
            &json!([{"op":"update","id":"AS-1","expected_version":v1,"set":{"checked":"2026-01-01"}}]),
            None,
        )
        .unwrap_err();
    assert!(format!("{:?}", r.problems).contains("AS-012"), "{r:?}");
    let confirm = |v: &str| json!([{"op":"confirm","id":"AS-1","expected_version":v}]);
    run(&t, &me, confirm(&v1), "k-ok-1");
    let (waiting, unchecked, v2) = waits(&t);
    assert!(!waiting && unchecked.is_empty());
    // the agent changes the serial: it waits again
    run(
        &t,
        &agent,
        json!([{"op":"update","id":"AS-1","expected_version":v2,"set":{"serial":"SYNTH-SERIAL-2"}}]),
        "k-edit-1",
    );
    let (waiting, unchecked, v3) = waits(&t);
    assert!(waiting);
    assert_eq!(unchecked, vec!["serial"]);
    // a confirm of what was shown before the change is refused
    let r = t.plan(&me, &confirm(&v2), None).unwrap_err();
    assert_eq!(r.problems[0].code, "conflict", "{r:?}");
    // confirming again, though it says confirmed already
    run(&t, &me, confirm(&v3), "k-ok-2");
    assert!(!waits(&t).0);
}

/// `n` synthetic assets an agent added with a serial, each waiting; the
/// confirm op of each at the version shown.
fn waiting_assets(t: &Tron<MemStore>, n: usize) -> Vec<Value> {
    let agent = Principal::mcp("claude", "s1");
    (1..=n)
        .map(|i| {
            let ops = json!([{"op":"create","kind":"asset","fields":{
                "name": format!("Synthetic tool {i}"), "serial": format!("SYNTH-{i}")}}]);
            run(t, &agent, ops, &format!("k-many-{i}"));
            json!({"op":"confirm","id":format!("AS-{i}"),"expected_version":shown(t, &format!("AS-{i}"))})
        })
        .collect()
}

fn shown(t: &Tron<MemStore>, id: &str) -> String {
    let n = flynnos_items::plan::parse_id(&**t.reader().schema(), id).unwrap();
    t.reader().read(|v, _| format!("v:{}", v.items[&n].version))
}

/// How many assets still wait.
fn still_waiting(t: &Tron<MemStore>) -> usize {
    t.reader().read(|v, _| {
        v.items
            .values()
            .filter(|i| i.kind == "asset" && flynnos_assets::computed::waits_for_owner(v, i))
            .count()
    })
}

fn owner() -> Principal {
    Principal::web_owner("flynn", "portal:s-1", CRED)
}

/// FT-2012, Flynn's yes 2026-12-30: one check confirms a list of up to 25.
#[test]
fn one_step_up_confirms_up_to_25_assets_and_names_each_in_the_digest() {
    let t = boot();
    let ops = waiting_assets(&t, 25);
    let me = owner();
    let list = Value::Array(ops.clone());
    // another id or version in any one op is another action, and approving
    // that one applies nothing
    for (i, (key, other)) in [("id", "AS-99"), ("expected_version", "v:99")]
        .into_iter()
        .enumerate()
    {
        let p = t.plan(&me, &list, None).unwrap_or_else(|r| panic!("{r:?}"));
        let mut changed = list.clone();
        changed[24][key] = json!(other);
        let changed =
            flynnos_tron::step_up::action_digest("portal:s-1", p.n, &changed, &p.planned.digest);
        assert_ne!(t.step_up_action(&me, p.n).unwrap(), changed);
        let done = t.apply_step_up(&me, p.n, &format!("k-tampered-{i}"), &changed);
        assert!(!matches!(done, Ok(Done::Applied(_))), "{done:?}");
    }
    let p = t.plan(&me, &list, None).unwrap_or_else(|r| panic!("{r:?}"));
    let action = t.step_up_action(&me, p.n).unwrap();
    assert_eq!(
        action,
        flynnos_tron::step_up::action_digest("portal:s-1", p.n, &list, &p.planned.digest)
    );
    assert_eq!(still_waiting(&t), 25);
    let rc = match t.apply_step_up(&me, p.n, "k-all", &action).unwrap() {
        Done::Applied(a) => a.committed.no,
        other => panic!("{other:?}"),
    };
    assert_eq!(still_waiting(&t), 0);
    assert_eq!(
        t.reader()
            .read(|v, _| v.journal[&rc].blob["passkey"].clone()),
        json!(CRED)
    );
}

#[test]
fn a_list_with_anything_but_versioned_confirms_of_assets_is_refused_whole() {
    let t = boot();
    let ops = waiting_assets(&t, 26);
    let good = ops[0].clone();
    let agent = Principal::mcp("claude", "s1");
    run(
        &t,
        &agent,
        json!([{"op":"create","kind":"task","fields":{"subject":"Synthetic task"}}]),
        "k-task-1",
    );
    let task = json!({"op":"confirm","id":"FT-1","expected_version":shown(&t, "FT-1")});
    let mut unversioned = ops[1].clone();
    unversioned
        .as_object_mut()
        .unwrap()
        .remove("expected_version");
    let update =
        json!({"op":"update","id":"AS-2","expected_version":shown(&t, "AS-2"),"set":{"name":"x"}});
    let bad = [
        // a non-confirm op in the list
        json!([good, update]),
        json!([good, {"op":"add_category","code":"synth","label":"Synth"}]),
        // a confirm of something that is not an asset, mixed with one that is
        json!([good, task]),
        // no version
        json!([good, unversioned]),
        // the same asset twice, however it is spelled
        json!([good, good]),
        json!([good, {"op":"confirm","id":"as-1","expected_version":good["expected_version"]}]),
        // a 26th
        Value::Array(ops.clone()),
    ];
    for list in bad {
        let r = t.plan(&owner(), &list, None).unwrap_err();
        assert!(
            r.problems.iter().any(|p| p.code == "not_permitted"),
            "{list}: {r:?}"
        );
        assert!(
            t.apply_inline(&owner(), &list, "k-bad-list").is_err(),
            "{list}"
        );
    }
    assert_eq!(still_waiting(&t), 26, "nothing was written");
}

#[test]
fn one_asset_changed_after_the_check_refuses_the_whole_list() {
    let t = boot();
    let ops = waiting_assets(&t, 3);
    let me = owner();
    let list = Value::Array(ops);
    let p = t.plan(&me, &list, None).unwrap_or_else(|r| panic!("{r:?}"));
    let action = t.step_up_action(&me, p.n).unwrap();
    run(
        &t,
        &Principal::mcp("claude", "s1"),
        json!([{"op":"update","id":"AS-2","expected_version":shown(&t, "AS-2"),"set":{"serial":"SYNTH-NEW"}}]),
        "k-change-1",
    );
    let done = t.apply_step_up(&me, p.n, "k-late", &action);
    assert!(!matches!(done, Ok(Done::Applied(_))), "{done:?}");
    assert_eq!(still_waiting(&t), 3, "not one of them was confirmed");
    // and it can no longer be planned as it was shown
    let r = t.plan(&me, &list, None).unwrap_err();
    assert_eq!(r.problems[0].code, "conflict", "{r:?}");
    assert_eq!(r.problems[0].path, "/ops/1/expected_version");
}

/// FT-2012: a step-up confirm names the version that was shown.
#[test]
fn a_step_up_confirm_without_a_version_is_refused() {
    let t = boot();
    waiting_assets(&t, 1);
    let ops = json!([{"op":"confirm","id":"AS-1"}]);
    let r = t.plan(&owner(), &ops, None).unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(t.apply_inline(&owner(), &ops, "k-no-version").is_err());
    assert_eq!(still_waiting(&t), 1);
}

/// FT-2012: Flynn undoing an agent's second serial puts the agent's first one
/// back; he never checked it, so it still waits.
#[test]
fn an_undo_by_the_owner_does_not_make_an_agents_serial_his() {
    let t = boot();
    waiting_assets(&t, 1);
    let rc = run(
        &t,
        &Principal::mcp("claude", "s1"),
        json!([{"op":"update","id":"AS-1","expected_version":shown(&t, "AS-1"),"set":{"serial":"SYNTH-SECOND"}}]),
        "k-second-1",
    );
    run(
        &t,
        &owner(),
        json!([{"op":"undo","receipt":format!("rc-{rc}")}]),
        "k-undo-1",
    );
    assert_eq!(still_waiting(&t), 1);
    t.reader().read(|v, _| {
        let it = v.items.values().find(|i| i.kind == "asset").unwrap();
        assert_eq!(it.fields["serial"], json!("SYNTH-1"));
        assert_eq!(flynnos_assets::computed::unchecked(v, it), vec!["serial"]);
    });
}
