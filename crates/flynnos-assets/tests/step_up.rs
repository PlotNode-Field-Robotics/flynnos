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
        json!([{"op":"confirm","id":id,"reason":"Seen it myself"}]),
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
