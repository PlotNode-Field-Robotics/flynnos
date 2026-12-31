//! WP-5 acceptance (tickets-spec §5, §10 WP-5): assets, places, meters,
//! append-only readings and corrections, the location rule, imports with
//! confidence and confirm, all through TRON over an in-memory store with the
//! tickets plugin beside it. Every value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::model::ItemState;
use flynnos_items::plan::Refused;
use flynnos_items::store::{Committed, CounterRng};
use flynnos_tron::{ApplyErr, Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

/// 2026-12-06T12:00Z.
const NOON: i64 = 1_796_558_400_000;

struct T {
    tron: Tron<MemStore>,
    keys: std::cell::Cell<u32>,
    clock: Arc<ManualClock>,
}

fn boot() -> T {
    boot_in(flynnos_assets::computed::utc())
}

fn boot_in(off: flynnos_assets::computed::OffsetFn) -> T {
    let clock = Arc::new(ManualClock::new(NOON));
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(off)).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    T {
        tron,
        keys: std::cell::Cell::new(0),
        clock,
    }
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

fn connector() -> Principal {
    Principal::connector("ha-import", "c1")
}

fn codes(r: &Refused) -> Vec<&'static str> {
    r.problems.iter().map(|p| p.code).collect()
}

fn mentions(r: &Refused, what: &str) -> bool {
    format!("{:?}", r.problems).contains(what)
}

impl T {
    fn owner(&self) -> Principal {
        let cli = Principal::cli("flynn", "cli-1");
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli-1".to_vec(),
            signature: b"ok".to_vec(),
        };
        self.tron.owner(&cli, &proof).expect("a valid proof")
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-assets-{:06}", self.keys.get())
    }

    fn try_run(&self, who: &Principal, ops: Value) -> Result<Committed, Refused> {
        let p = self.tron.plan(who, &ops, None)?;
        match self.tron.apply(who, p.n, &self.key()) {
            Ok(Done::Applied(a)) => Ok(a.committed),
            Ok(other) => panic!("{other:?}"),
            Err(ApplyErr::Failed { failure, .. }) => Err(Refused {
                problems: failure.problems,
                lead: Some(failure.code),
                ..Default::default()
            }),
            Err(e) => panic!("{e:?}"),
        }
    }

    fn run(&self, who: &Principal, ops: Value) -> Committed {
        self.try_run(who, ops.clone())
            .unwrap_or_else(|r| panic!("{ops} refused: {:?}", r.problems))
    }

    fn refused(&self, who: &Principal, ops: Value) -> Refused {
        match self.try_run(who, ops.clone()) {
            Ok(_) => panic!("{ops} was not refused"),
            Err(r) => r,
        }
    }

    /// apply without a plan (merge-safe ops only); the new ids.
    fn inline(&self, who: &Principal, ops: Value) -> Result<Vec<String>, String> {
        match self.tron.apply_inline(who, &ops, &self.key()) {
            Ok(Done::Applied(a)) => Ok(a
                .committed
                .created
                .iter()
                .map(|(id, _)| flynnos_items::ids::display(*id))
                .collect()),
            Ok(other) => panic!("{other:?}"),
            Err(e) => Err(format!("{e:?}")),
        }
    }

    fn create(&self, who: &Principal, kind: &str, fields: Value) -> String {
        let c = self.run(who, json!([{"op":"create","kind":kind,"fields":fields}]));
        flynnos_items::ids::display(c.created[0].0)
    }

    fn created(&self, c: &Committed) -> String {
        flynnos_items::ids::display(c.created[0].0)
    }

    fn item(&self, id: &str) -> ItemState {
        let schema = self.tron.reader().schema().clone();
        let n = flynnos_items::plan::parse_id(&*schema, id).unwrap();
        self.tron
            .reader()
            .read(|v, _| v.items.get(&n).cloned())
            .unwrap()
    }

    fn v(&self, id: &str) -> String {
        format!("v:{}", self.item(id).version)
    }

    fn computed(&self, id: &str) -> serde_json::Map<String, Value> {
        let schema = self.tron.reader().schema().clone();
        let it = self.item(id);
        self.tron
            .reader()
            .read(|v, now| schema.computed(v, &it, now))
    }

    fn registry(&self, name: &str) -> Value {
        let schema = self.tron.reader().schema().clone();
        self.tron
            .reader()
            .read(|v, now| schema.registry(v, now, name))
            .unwrap()
    }

    /// An asset (as the owner, so it is confirmed) with an odometer.
    fn kia(&self) -> String {
        let o = self.owner();
        let a = self.create(
            &o,
            "asset",
            json!({"name":"Test car","type":"vehicle","confirm":"confirmed"}),
        );
        self.run(
            &o,
            json!([{"op":"add_meter","id":a,"name":"odometer","unit":"mi","kind":"counter"}]),
        );
        a
    }

    fn place(&self, name: &str) -> String {
        self.create(
            &self.owner(),
            "place",
            json!({"name": name, "type": "building"}),
        )
    }
}

// ------------------------------------------------------------- readings

#[test]
fn a_reading_is_never_changed_by_any_op() {
    let t = boot();
    let a = t.kia();
    let ids = t
        .inline(
            &agent(),
            json!([{"op":"record_meter","asset":a,"meter":"odometer","value":104230}]),
        )
        .unwrap();
    let rd = &ids[0];
    assert!(rd.starts_with("RD-"), "{rd}");
    let v = t.v(rd);
    for (who, op) in [
        (
            agent(),
            json!({"op":"update","id":rd,"expected_version":v,"set":{"value":1}}),
        ),
        (
            t.owner(),
            json!({"op":"update","id":rd,"expected_version":v,"set":{"note":"x"}}),
        ),
        (agent(), json!({"op":"close","id":rd,"expected_version":v})),
        (agent(), json!({"op":"void","id":rd,"expected_version":v})),
    ] {
        let r = t.refused(&who, json!([op]));
        assert!(mentions(&r, "AS-003"), "{op}: {:?}", r.problems);
    }
    assert_eq!(t.item(rd).fields["value"], json!(104230));
    assert_eq!(t.item(rd).version, 1);
}

#[test]
fn corrects_hides_the_old_reading_in_reads_not_in_history() {
    let t = boot();
    let a = t.kia();
    let c = t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":10423,"at":"2026-12-05"}]),
    );
    let wrong = t.created(&c);
    assert_eq!(t.computed(&a)["meters"]["odometer"]["value"], json!(10423));
    let c = t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":104230,"corrects":wrong}]),
    );
    let fix = t.created(&c);
    // the correction took the corrected reading's date
    assert_eq!(t.item(&fix).fields["at"], json!("2026-12-05"));
    let m = &t.computed(&a)["meters"]["odometer"];
    assert_eq!(m["value"], json!(104230));
    assert_eq!(m["reading"], json!(fix));
    // the wrong one is still there, unchanged, and says who fixed it
    assert_eq!(t.item(&wrong).fields["value"], json!(10423));
    assert_eq!(t.computed(&wrong)["corrected_by"], json!(fix));
    // a correction names a reading of the same asset and meter
    t.run(
        &t.owner(),
        json!([{"op":"add_meter","id":a,"name":"runtime","unit":"h","kind":"counter"}]),
    );
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"runtime","value":3,"corrects":wrong}]),
    );
    assert!(mentions(&r, "AS-005"), "{:?}", r.problems);
}

#[test]
fn a_correction_of_a_reading_with_no_at_takes_its_recorded_time() {
    // FT-960: meters.at of the correction is the corrected reading's time
    let t = boot();
    let a = t.kia();
    let c = t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":10423}]),
    );
    let wrong = t.created(&c);
    let before = t.computed(&a)["meters"]["odometer"]["at"].clone();
    // time passes before the correction is recorded
    t.clock.advance(90_000);
    let c = t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":104230,"corrects":wrong}]),
    );
    let fix = t.created(&c);
    assert!(t.item(&fix).fields.get("at").is_some());
    let m = &t.computed(&a)["meters"]["odometer"];
    assert_eq!(m["reading"], json!(fix));
    assert_eq!(
        m["at"], before,
        "the correction keeps the corrected reading's time"
    );
}

#[test]
fn readings_must_fit_the_meter() {
    let t = boot();
    let a = t.kia();
    // no such meter: the op says how to add it
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"firmware","value":"1.4.2"}]),
    );
    assert_eq!(codes(&r), vec!["not_found"]);
    assert!(mentions(&r, "add_meter"));
    // a counter takes a number
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":"lots"}]),
    );
    assert!(mentions(&r, "counter meter"), "{:?}", r.problems);
    // the same check holds for a plain create, which skips the op's help
    let r = t.refused(
        &agent(),
        json!([{"op":"create","kind":"reading","fields":{"asset":a,"meter":"nope","value":1,"source":{"type":"manual"}}}]),
    );
    assert!(mentions(&r, "AS-004"), "{:?}", r.problems);
    // a text meter takes text; the owner made the meter list, so an agent
    // adding to it says why (KR-001)
    let r = t.refused(
        &agent(),
        json!([{"op":"add_meter","id":a,"name":"firmware","unit":"text","kind":"text"}]),
    );
    assert!(mentions(&r, "KR-001"), "{:?}", r.problems);
    t.run(
        &agent(),
        json!([{"op":"add_meter","id":a,"name":"firmware","unit":"text","kind":"text","reason":"the unit reports firmware over OTA"}]),
    );
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"firmware","value":"1.4.2","source":{"type":"device","ref":"ota"}}]),
    );
    assert_eq!(
        t.computed(&a)["meters"]["firmware"]["value"],
        json!("1.4.2")
    );
    // a whole float is refused, so readings hash the same everywhere
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":5.0}]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
}

#[test]
fn a_counter_going_down_is_refused_unless_reset_or_corrected() {
    let t = boot();
    let a = t.kia();
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":500}]),
    );
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":400}]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
    assert!(mentions(&r, "only goes up"), "{:?}", r.problems);
    // equal is fine; a reset is fine
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":500}]),
    );
    let p = t
        .tron
        .plan(
            &agent(),
            &json!([{"op":"record_meter","asset":a,"meter":"odometer","value":3,"reset":true}]),
            None,
        )
        .unwrap();
    assert!(p.planned.warnings.is_empty(), "{:?}", p.planned.warnings);
}

/// FT-1584: each asset op sees the meters earlier ops of its plan added.
#[test]
fn two_add_meters_on_one_asset_in_one_plan_keep_both() {
    let t = boot();
    let o = t.owner();
    let a = t.create(&o, "asset", json!({"name":"Test loader","type":"vehicle"}));
    t.run(
        &o,
        json!([
            {"op":"add_meter","id":a,"name":"odometer","unit":"mi","kind":"counter"},
            {"op":"add_meter","id":a,"name":"hours","unit":"h","kind":"counter"},
            {"op":"record_meter","asset":a,"meter":"odometer","value":5}
        ]),
    );
    let defs = &t.item(&a).fields["meter_defs"];
    assert_eq!(defs.as_array().map(Vec::len), Some(2), "{defs}");
    assert_eq!(t.computed(&a)["meters"]["odometer"]["value"], json!(5));
}

/// FT-1584: an add_meter after an unset in the same plan starts a new list.
#[test]
fn add_meter_after_an_unset_holds_only_the_new_meter() {
    let t = boot();
    let o = t.owner();
    let a = t.kia();
    t.run(
        &o,
        json!([
            {"op":"update","id":a,"expected_version":t.v(&a),"unset":["meter_defs"]},
            {"op":"add_meter","id":a,"name":"cycles","unit":"h","kind":"counter"}
        ]),
    );
    assert_eq!(
        t.item(&a).fields["meter_defs"],
        json!([{"name":"cycles","unit":"h","kind":"counter"}])
    );
}

/// FT-1587: the counter check reads a bare date in the home zone.
#[test]
fn an_older_reading_before_a_bare_date_is_accepted_at_home() {
    let t = boot_in(Arc::new(|_| -7 * 3600));
    let a = t.kia();
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":200,"at":"2026-12-06"}]),
    );
    let p = t
        .tron
        .plan(
            &agent(),
            &json!([{"op":"record_meter","asset":a,"meter":"odometer","value":100,"at":"2026-12-06T03:00:00Z"}]),
            None,
        )
        .unwrap();
    assert!(p.planned.warnings.is_empty(), "{:?}", p.planned.warnings);
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":100,"at":"2026-12-06T03:00:00Z"}]),
    );
    assert_eq!(t.computed(&a)["meters"]["odometer"]["value"], json!(200));
}

/// FT-1588: a correction is still warned about, and one plan is checked too.
#[test]
fn the_counter_check_covers_corrections_and_one_plan() {
    let t = boot();
    let a = t.kia();
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":1000,"at":"2026-12-04"}]),
    );
    let c = t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":10500,"at":"2026-12-05"}]),
    );
    let typo = t.created(&c);
    let warned = |value: u32| {
        let p = t
            .tron
            .plan(
                &agent(),
                &json!([{"op":"record_meter","asset":a,"meter":"odometer","value":value,"corrects":typo}]),
                None,
            )
            .unwrap();
        p.planned
            .warnings
            .iter()
            .any(|w| w.code == "meter_went_backwards")
    };
    assert!(warned(105));
    assert!(!warned(1050));
    let b = t.kia();
    let r = t.refused(
        &agent(),
        json!([
            {"op":"record_meter","asset":b,"meter":"odometer","value":100},
            {"op":"record_meter","asset":b,"meter":"odometer","value":90}
        ]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
    assert!(mentions(&r, "only goes up"), "{:?}", r.problems);
}

#[test]
fn asset_times_show_in_the_home_zone() {
    let phx: flynnos_assets::computed::OffsetFn = Arc::new(|_| -7 * 3600);
    let t = boot_in(phx);
    let a = t.kia();
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":5,"at":"2026-12-06T18:30:00+09:00"}]),
    );
    assert_eq!(
        t.computed(&a)["meters"]["odometer"]["at"],
        json!("2026-12-06T02:30:00-07:00")
    );
    // FT-961: the stored at is the same instant in UTC, whatever offset was typed
    let stored = t.computed(&a)["meters"]["odometer"]["reading"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(t.item(&stored).fields["at"], json!("2026-12-06T09:30:00Z"));
    // a reading with no at takes the record time, also in home time
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":6}]),
    );
    assert_eq!(
        t.computed(&a)["meters"]["odometer"]["at"],
        json!("2026-12-06T05:00:00-07:00")
    );
}

#[test]
fn asset_ops_take_asset_and_meter_names_like_record_meter() {
    let t = boot();
    let o = t.owner();
    let a = t.create(&o, "asset", json!({"name":"Test pump","type":"appliance"}));
    t.run(
        &o,
        json!([
            {"op":"add_meter","asset":a,"meter":"hours","unit":"h","kind":"counter"},
            {"op":"confirm","asset":a}
        ]),
    );
    t.run(
        &o,
        json!([{"op":"record_meter","asset":a,"meter":"hours","value":3}]),
    );
    assert_eq!(t.computed(&a)["meters"]["hours"]["value"], json!(3));
}

#[test]
fn a_wrong_value_type_names_the_meter_kind() {
    let t = boot();
    let a = t.kia();
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":"abc"}]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
    assert!(mentions(&r, "counter meter"), "{:?}", r.problems);
    assert!(!mentions(&r, "add the meter first"), "{:?}", r.problems);
}

#[test]
fn readings_go_in_one_apply_call_and_other_ops_still_need_a_plan() {
    let t = boot();
    let a = t.kia();
    let pl = t.place("Garage");
    let ops: Vec<Value> = (0..150)
        .map(|i| json!({"op":"record_meter","asset":a,"meter":"odometer","value":1000 + i}))
        .chain([json!({"op":"locate","asset":a,"place":pl})])
        .collect();
    let ids = t.inline(&agent(), json!(ops)).unwrap();
    assert_eq!(ids.len(), 151);
    assert_eq!(t.computed(&a)["meters"]["odometer"]["value"], json!(1149));
    assert_eq!(t.computed(&a)["location"]["place"], json!(pl));
    // add_meter changes the asset: plan, then apply
    let e = t
        .inline(
            &agent(),
            json!([{"op":"add_meter","id":a,"name":"x","unit":"h","kind":"counter"}]),
        )
        .unwrap_err();
    assert!(e.contains("not_supported"), "{e}");
}

// ------------------------------------------------------------- location

fn radio(asset: &str, place: &str, at: &str, conf: f64) -> Value {
    json!({"op":"record_location","asset":asset,"place":place,"at":at,"confidence":conf,
        "source":{"type":"radio","rssi_dbm":-87,"snr_db":7.5}})
}

#[test]
fn manual_location_holds_against_a_weak_radio_reading() {
    let t = boot();
    let a = t.kia();
    let (garage, shed) = (t.place("Garage"), t.place("Shed"));
    t.run(
        &t.owner(),
        json!([{"op":"locate","asset":a,"place":garage,"at":"2026-12-06T10:00:00Z"}]),
    );
    let l = &t.computed(&a)["location"];
    assert_eq!(l["place"], json!(garage));
    assert_eq!(l["confirmed"], json!(true));
    t.run(
        &agent(),
        json!([radio(&a, &shed, "2026-12-06T10:05:00Z", 0.5)]),
    );
    assert_eq!(t.computed(&a)["location"]["place"], json!(garage));
    // a strong one moves it, unconfirmed
    t.run(
        &agent(),
        json!([radio(&a, &shed, "2026-12-06T10:06:00Z", 0.9)]),
    );
    let l = &t.computed(&a)["location"];
    assert_eq!(l["place"], json!(shed));
    assert_eq!(l["confirmed"], json!(false));
    assert_eq!(l["source"], json!("radio"));
    // and the place list counts it there
    let places = t.registry("@places");
    let shed_row = places["places"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!(shed))
        .unwrap()
        .clone();
    assert_eq!(shed_row["assets"], json!(1));
}

#[test]
fn three_weak_readings_in_thirty_minutes_move_it_and_three_spread_out_do_not() {
    let t = boot();
    let a = t.kia();
    let (garage, shed) = (t.place("Garage"), t.place("Shed"));
    t.run(
        &t.owner(),
        json!([{"op":"locate","asset":a,"place":garage,"at":"2026-12-06T08:00:00Z"}]),
    );
    // spread over 50 minutes: no move
    t.run(
        &agent(),
        json!([
            radio(&a, &shed, "2026-12-06T08:10:00Z", 0.3),
            radio(&a, &shed, "2026-12-06T08:35:00Z", 0.3),
            radio(&a, &shed, "2026-12-06T09:00:00Z", 0.3)
        ]),
    );
    assert_eq!(t.computed(&a)["location"]["place"], json!(garage));
    // a reading that agrees ends the run
    t.run(
        &t.owner(),
        json!([
            {"op":"locate","asset":a,"place":garage,"at":"2026-12-06T09:30:00Z"},
            radio(&a, &shed, "2026-12-06T09:40:00Z", 0.3),
            radio(&a, &garage, "2026-12-06T09:41:00Z", 0.3),
            radio(&a, &shed, "2026-12-06T09:42:00Z", 0.3),
            radio(&a, &shed, "2026-12-06T09:43:00Z", 0.3)
        ]),
    );
    assert_eq!(t.computed(&a)["location"]["place"], json!(garage));
    // the third in a row within 30 minutes moves it
    t.run(
        &agent(),
        json!([radio(&a, &shed, "2026-12-06T10:00:00Z", 0.3)]),
    );
    assert_eq!(t.computed(&a)["location"]["place"], json!(shed));
    // a manual locate always wins again
    t.run(
        &t.owner(),
        json!([{"op":"locate","asset":a,"place":garage,"at":"2026-12-06T10:30:00Z"}]),
    );
    assert_eq!(t.computed(&a)["location"]["confirmed"], json!(true));
    // a radio reading names its receiver, which must be a live asset
    let r = t.refused(
        &agent(),
        json!([{"op":"record_location","asset":a,"place":shed,"source":{"type":"radio","receiver":"AS-99"}}]),
    );
    assert!(mentions(&r, "AS-004"), "{:?}", r.problems);
}

// ------------------------------------------------------- imports, review

#[test]
fn imports_arrive_unconfirmed_and_reimports_do_not_duplicate() {
    let t = boot();
    let imp = |seen: &str| {
        json!([{"op":"import_asset","source":"ha","external_id":"dev-0001","seen_at":seen,
            "fields":{"name":"Test freezer","type":"appliance"}}])
    };
    let c = t.run(&agent(), imp("2026-12-05"));
    let a = t.created(&c);
    assert_eq!(t.item(&a).fields["confirm"], json!("unconfirmed"));
    let c = t.run(&agent(), imp("2026-12-06"));
    assert!(c.created.is_empty(), "a re-import made {:?}", c.created);
    assert_eq!(t.item(&a).fields["import"]["seen_at"], json!("2026-12-06"));
    // an import cannot confirm itself
    let r = t.refused(
        &agent(),
        json!([{"op":"import_asset","source":"ha","external_id":"dev-0002","fields":{"name":"x","confirm":"confirmed"}}]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
    // the brief lists it for review
    let schema = t.tron.reader().schema().clone();
    let b = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["review"]["count"], json!(1));
}

#[test]
fn an_asset_flynn_adds_in_the_portal_is_confirmed_as_it_is_made() {
    let t = boot();
    let flynn = Principal::web_human("flynn", "portal:s-1");
    let new = |name: &str| json!([{"op":"create","kind":"asset","fields":{"name":name,"confirm":"confirmed"}}]);
    // an agent writes first, so the ledger has a record a person's write rests on
    let c = t.run(
        &agent(),
        json!([{"op":"create","kind":"asset","fields":{"name":"Synthetic pump"}}]),
    );
    let b = t.created(&c);
    let c = t.run(&flynn, new("Synthetic drill"));
    let a = t.created(&c);
    assert_eq!(t.item(&a).fields["confirm"], json!("confirmed"));
    // nobody else gets the exception
    for who in [agent(), Principal::human("flynn", "s-form")] {
        let r = t.refused(&who, new("Synthetic saw"));
        assert!(mentions(&r, "AS-002"), "{r:?}");
    }
    // and only for a new asset: confirming one that exists still needs the owner
    let r = t.refused(&flynn, json!([{"op":"confirm","id":b}]));
    assert!(mentions(&r, "AS-002"), "{r:?}");
}

#[test]
fn a_non_owner_confirms_only_at_confidence_090_or_more() {
    let t = boot();
    // a connector's import: the agent did not suggest it (AS-011)
    let c = t.run(
        &connector(),
        json!([{"op":"import_asset","source":"eero","external_id":"cl-1","fields":{"name":"Test phone","type":"phone"}}]),
    );
    let a = t.created(&c);
    // confirm without an assessment: refused
    let r = t.refused(&agent(), json!([{"op":"confirm","id":a}]));
    assert_eq!(codes(&r), vec!["not_permitted"]);
    assert!(mentions(&r, "AS-002"));
    // assess needs a reason
    let r = t.refused(&agent(), json!([{"op":"assess","id":a,"confidence":0.85}]));
    assert_eq!(codes(&r), vec!["invalid_argument"]);
    t.run(
        &agent(),
        json!([{"op":"assess","id":a,"confidence":0.85,"reason":"name matches, model unclear"}]),
    );
    let rv = &t.item(&a).fields["review"];
    assert_eq!(rv["confidence"], json!(0.85));
    assert_eq!(rv["by"], json!("claude"));
    assert_eq!(rv["reason"], json!("name matches, model unclear"));
    let r = t.refused(&agent(), json!([{"op":"confirm","id":a}]));
    assert_eq!(codes(&r), vec!["not_permitted"]);
    // assess and confirm in one batch, at 0.95: allowed
    t.run(
        &agent(),
        json!([
            {"op":"assess","id":a,"confidence":0.95,"reason":"model seen on the box"},
            {"op":"confirm","id":a}
        ]),
    );
    assert_eq!(t.item(&a).fields["confirm"], json!("confirmed"));
    // the owner confirms whatever the confidence, in bulk with where
    for n in 2..5 {
        t.run(
            &agent(),
            json!([{"op":"import_asset","source":"eero","external_id":format!("cl-{n}"),"fields":{"name":format!("Test device {n}")}}]),
        );
    }
    let c = t.run(
        &t.owner(),
        json!([{"op":"update","where":{"kinds":["asset"],"filter":{"confirm":"unconfirmed"}},"all":true,"set":{"confirm":"confirmed"}}]),
    );
    assert_eq!(c.touched.len(), 3);
    // an agent ignoring one says why
    let c = t.run(
        &agent(),
        json!([{"op":"import_asset","source":"eero","external_id":"cl-9","fields":{"name":"Test guest phone"}}]),
    );
    let g = t.created(&c);
    let r = t.refused(&agent(), json!([{"op":"ignore","id":g}]));
    assert_eq!(codes(&r), vec!["not_permitted"]);
    t.run(
        &agent(),
        json!([{"op":"ignore","id":g,"reason":"a guest device, seen once"}]),
    );
    assert_eq!(t.item(&g).fields["confirm"], json!("ignored"));
}

// ------------------------------------------------- assets, places, links

#[test]
fn assets_nest_handles_are_unique_and_types_own_their_fields() {
    let t = boot();
    let o = t.owner();
    let a = t.create(
        &o,
        "asset",
        json!({"name":"Test truck","handle":"truck","type":"vehicle","tire_size":"265/70R17","confirm":"confirmed"}),
    );
    assert_eq!(t.item(&a).fields["lifecycle"], json!("in_service"));
    let c = t.run(
        &o,
        json!([{"op":"create","kind":"asset","parent":a,"fields":{"name":"Test radio","type":"network"}}]),
    );
    let part = t.created(&c);
    assert_eq!(t.item(&part).parent, Some(t.item(&a).id));
    let r = t.refused(
        &o,
        json!([{"op":"create","kind":"asset","fields":{"name":"Other","handle":"truck"}}]),
    );
    assert!(mentions(&r, "AS-001"), "{:?}", r.problems);
    let r = t.refused(
        &o,
        json!([{"op":"create","kind":"asset","fields":{"name":"Battery","type":"power","fuel":"diesel"}}]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
    // places nest under places
    let site = t.place("Test site");
    let c = t.run(
        &o,
        json!([{"op":"create","kind":"place","parent":site,"fields":{"name":"Shed","type":"building"}}]),
    );
    let shed = t.created(&c);
    assert_eq!(t.registry("@places")["places"][1]["parent"], json!(site));
    let r = t.refused(
        &o,
        json!([{"op":"create","kind":"asset","parent":shed,"fields":{"name":"x"}}]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
}

#[test]
fn tickets_link_to_assets_and_the_asset_log_lists_them() {
    let t = boot();
    let a = t.kia();
    let c = t.run(
        &agent(),
        json!([{"op":"create","kind":"maintenance","fields":{"subject":"oil change"},"links":[{"type":"about","to":a}]}]),
    );
    let ft = t.created(&c);
    assert_eq!(t.computed(&a)["log"], json!([ft]));
    // the Knowledge Store namespace (KS-n) is reserved: refused until its
    // plugin registers, while url: references work today
    let r = t.refused(
        &agent(),
        json!([{"op":"link","from":a,"type":"references","to":"KS-1"}]),
    );
    assert_eq!(codes(&r), vec!["not_supported"]);
    t.run(
        &agent(),
        json!([{"op":"link","from":a,"type":"references","to":"url:https://example.com/manual.pdf"}]),
    );
    // the meter registry shows the latest value
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":42}]),
    );
    let m = t.registry("@meters");
    assert_eq!(m["meters"][0]["latest"], json!(42));
}

// ------------------------------------------------------- review fixes

#[test]
fn only_the_owner_switches_show_in_ha_on() {
    let t = boot();
    let a = t.create(&t.owner(), "asset", json!({"name":"Test generator"}));
    // an agent cannot switch it on, on an update or at create
    let r = t.refused(
        &agent(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"show_in_ha":true}}]),
    );
    assert_eq!(codes(&r), vec!["not_permitted"]);
    assert!(mentions(&r, "AS-010"), "{:?}", r.problems);
    let r = t.refused(
        &agent(),
        json!([{"op":"create","kind":"asset","fields":{"name":"x","show_in_ha":true}}]),
    );
    assert!(mentions(&r, "AS-010"), "{:?}", r.problems);
    assert_ne!(t.item(&a).fields.get("show_in_ha"), Some(&json!(true)));
    // ... nor can a connector
    let r = t
        .try_run(
            &connector(),
            json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"show_in_ha":true}}]),
        )
        .expect_err("a connector is refused");
    assert!(mentions(&r, "AS-010"), "{:?}", r.problems);
    // the owner can, and an agent may still switch it off
    t.run(
        &t.owner(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"show_in_ha":true}}]),
    );
    assert_eq!(t.item(&a).fields["show_in_ha"], json!(true));
    t.run(
        &agent(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"show_in_ha":false},"reason":"no longer wanted in HA"}]),
    );
    assert_eq!(t.item(&a).fields["show_in_ha"], json!(false));
}

#[test]
fn ignoring_by_any_op_needs_a_reason_from_a_non_owner() {
    let t = boot();
    let c = t.run(
        &agent(),
        json!([{"op":"import_asset","source":"eero","external_id":"cl-1","fields":{"name":"Test guest phone"}}]),
    );
    let a = t.created(&c);
    let r = t.refused(
        &agent(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"confirm":"ignored"}}]),
    );
    assert!(mentions(&r, "AS-006"), "{:?}", r.problems);
    // a create straight into ignored is the same
    let r = t.refused(
        &agent(),
        json!([{"op":"create","kind":"asset","fields":{"name":"x","confirm":"ignored"}}]),
    );
    assert!(mentions(&r, "AS-006"), "{:?}", r.problems);
    t.run(
        &agent(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"confirm":"ignored"},"reason":"a guest device"}]),
    );
    // the owner needs none
    t.run(
        &t.owner(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"confirm":"unconfirmed"}}]),
    );
    t.run(
        &t.owner(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":{"confirm":"ignored"}}]),
    );
}

#[test]
fn a_connector_cannot_review_or_confirm_and_never_writes_manual_readings() {
    let t = boot();
    // a connector's own create, confirmed with its own review: refused
    let r = t.refused(
        &connector(),
        json!([{"op":"create","kind":"asset","fields":{"name":"x","confirm":"confirmed",
            "review":{"confidence":0.99,"reason":"trust me","by":"claude"}}}]),
    );
    assert!(mentions(&r, "AS-007"), "{:?}", r.problems);
    // its import is fine, and so is a re-import
    let c = t.run(
        &connector(),
        json!([{"op":"import_asset","source":"ha","external_id":"dev-7","fields":{"name":"Test sensor"}}]),
    );
    let a = t.created(&c);
    t.run(
        &connector(),
        json!([{"op":"import_asset","source":"ha","external_id":"dev-7","fields":{"name":"Test sensor"}}]),
    );
    // but not a review or a confirm by update
    for set in [
        json!({"review":{"confidence":0.99,"reason":"x"}}),
        json!({"confirm":"confirmed"}),
    ] {
        let r = t.refused(
            &connector(),
            json!([{"op":"update","id":a,"expected_version":t.v(&a),"set":set}]),
        );
        assert!(mentions(&r, "AS-007"), "{set}: {:?}", r.problems);
    }
    // nor move its import identity onto another asset
    let b = t.create(&agent(), "asset", json!({"name":"Other"}));
    let r = t.refused(
        &connector(),
        json!([{"op":"update","id":a,"expected_version":t.v(&a),
            "set":{"import":{"source":"ha","external_id":"dev-8","seen_at":"2026-12-06"}}}]),
    );
    assert!(mentions(&r, "AS-007"), "{:?}", r.problems);
    // a review written by the owner is trusted for an agent's confirm
    t.run(
        &t.owner(),
        json!([{"op":"update","id":b,"expected_version":t.v(&b),"set":{"review":{"confidence":0.95,"reason":"seen it"}}}]),
    );
    t.run(&agent(), json!([{"op":"confirm","id":b}]));
    // readings: a connector's default source is device, never manual
    t.run(
        &t.owner(),
        json!([{"op":"add_meter","id":a,"name":"temp","unit":"°C","kind":"gauge"}]),
    );
    let ids = t
        .inline(
            &connector(),
            json!([{"op":"record_meter","asset":a,"meter":"temp","value":21.5}]),
        )
        .unwrap();
    assert_eq!(t.item(&ids[0]).fields["source"]["type"], json!("device"));
    let r = t.refused(
        &connector(),
        json!([{"op":"record_meter","asset":a,"meter":"temp","value":21.5,"source":{"type":"manual"}}]),
    );
    assert!(mentions(&r, "AS-004"), "{:?}", r.problems);
    let pl = t.place("Test room");
    let r = t.refused(
        &agent(),
        json!([{"op":"record_location","asset":a,"place":pl,"source":{"type":"manual"}}]),
    );
    assert_eq!(codes(&r), vec!["invalid_argument"]);
}

#[test]
fn correcting_an_owner_reading_needs_a_reason() {
    let t = boot();
    let a = t.kia();
    let c = t.run(
        &t.owner(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":900}]),
    );
    let old = t.created(&c);
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":9000,"corrects":old}]),
    );
    assert!(mentions(&r, "AS-008"), "{:?}", r.problems);
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":9000,"corrects":old,"reason":"photo of the dash shows 9000"}]),
    );
}

#[test]
fn imports_cannot_duplicate_even_when_planned_together() {
    let t = boot();
    let imp = json!([{"op":"import_asset","source":"ha","external_id":"dev-1","fields":{"name":"Test plug"}}]);
    // two plans made before either applies: the second apply is refused
    let p1 = t.tron.plan(&agent(), &imp, None).unwrap();
    let p2 = t.tron.plan(&agent(), &imp, None).unwrap();
    assert!(matches!(
        t.tron.apply(&agent(), p1.n, &t.key()),
        Ok(Done::Applied(_))
    ));
    match t.tron.apply(&agent(), p2.n, &t.key()) {
        Err(ApplyErr::Failed { failure, .. }) => {
            assert!(
                format!("{:?}", failure.problems).contains("AS-009"),
                "{failure:?}"
            )
        }
        other => panic!("{other:?}"),
    }
    // two in one batch too
    let r = t.refused(
        &agent(),
        json!([
            {"op":"import_asset","source":"ha","external_id":"dev-2","fields":{"name":"a"}},
            {"op":"import_asset","source":"ha","external_id":"dev-2","fields":{"name":"b"}}
        ]),
    );
    assert!(mentions(&r, "AS-009"), "{:?}", r.problems);
    // an asset made by hand with that id is matched, not duplicated
    let o = t.owner();
    let hand = t.create(
        &o,
        "asset",
        json!({"name":"Test fridge","confirm":"confirmed","external_ids":{"ha_device":"dev-3"}}),
    );
    let c = t.run(
        &connector(),
        json!([{"op":"import_asset","source":"ha","external_id":"dev-3","fields":{"name":"Fridge"}}]),
    );
    assert!(c.created.is_empty(), "{:?}", c.created);
    assert_eq!(
        t.item(&hand).fields["import"]["external_id"],
        json!("dev-3")
    );
    assert_eq!(t.item(&hand).fields["confirm"], json!("confirmed"));
}

#[test]
fn readings_are_not_from_the_future_and_hidden_assets_stay_out_of_registries() {
    let t = boot();
    let a = t.kia();
    let r = t.refused(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":1,"at":"2026-12-06T13:00:00Z"}]),
    );
    assert!(mentions(&r, "AS-004"), "{:?}", r.problems);
    t.run(
        &agent(),
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":1,"at":"2026-12-06T12:03:00Z"}]),
    );
    // an unconfirmed import's meters do not show in @meters
    let c = t.run(
        &agent(),
        json!([{"op":"import_asset","source":"ha","external_id":"dev-9",
            "fields":{"name":"Hidden","meter_defs":[{"name":"temp","unit":"°C","kind":"gauge"}]}}]),
    );
    let h = t.created(&c);
    let m = t.registry("@meters");
    assert!(
        m["meters"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["asset"] != json!(h)),
        "{m}"
    );
}

#[test]
fn the_location_window_slides() {
    let t = boot();
    let a = t.kia();
    let (garage, shed) = (t.place("Garage"), t.place("Shed"));
    t.run(
        &agent(),
        json!([
            {"op":"locate","asset":a,"place":garage,"at":"2026-12-06T08:00:00Z"},
            radio(&a, &shed, "2026-12-06T08:10:00Z", 0.3),
            radio(&a, &shed, "2026-12-06T08:35:00Z", 0.3),
            radio(&a, &shed, "2026-12-06T08:50:00Z", 0.3)
        ]),
    );
    // 08:10 fell out of the window at 08:50: two in it, no move
    assert_eq!(t.computed(&a)["location"]["place"], json!(garage));
    t.run(
        &agent(),
        json!([radio(&a, &shed, "2026-12-06T08:55:00Z", 0.3)]),
    );
    // 08:35, 08:50, 08:55: three within 30 minutes
    assert_eq!(t.computed(&a)["location"]["place"], json!(shed));
}

#[test]
fn bare_dates_are_read_in_the_home_zone() {
    // UTC-7 all year (no daylight saving)
    let clock = Arc::new(ManualClock::new(NOON));
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_assets::plugin(Arc::new(|_| -7 * 3600)))
        .unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let t = T {
        tron,
        keys: std::cell::Cell::new(0),
        clock,
    };
    let a = t.kia();
    // 03:00Z on the 6th is the evening of the 5th at home, so the bare
    // date "2026-12-06" (07:00Z) is the later reading
    t.run(
        &agent(),
        json!([
            {"op":"record_meter","asset":a,"meter":"odometer","value":200,"at":"2026-12-06"},
            {"op":"record_meter","asset":a,"meter":"odometer","value":100,"at":"2026-12-06T03:00:00Z"}
        ]),
    );
    assert_eq!(t.computed(&a)["meters"]["odometer"]["value"], json!(200));
}

/// FT-958: an agent does not vouch for an asset it suggested (AS-011):
/// it cannot assess or confirm one it created; another agent or the owner
/// can. An agent's locate is its own guess (source agent), shown
/// unconfirmed; a person's is manual and confirmed. An agent cannot write a
/// manual location reading by hand either.
#[test]
fn an_agent_does_not_vouch_for_its_own_asset_or_location() {
    let t = boot();
    let a = t.create(
        &agent(),
        "asset",
        json!({"name":"Test drill","type":"tool"}),
    );
    let r = t.refused(
        &agent(),
        json!([
            {"op":"assess","id":a,"confidence":0.95,"reason":"I made it up"},
            {"op":"confirm","id":a}
        ]),
    );
    assert!(mentions(&r, "AS-011"), "{:?}", r.problems);
    let r = t.refused(
        &agent(),
        json!([{"op":"assess","id":a,"confidence":0.5,"reason":"a guess"}]),
    );
    assert!(mentions(&r, "AS-011"), "{:?}", r.problems);
    // another agent may assess and confirm it
    let other = Principal::mcp("helper", "s2");
    t.run(
        &other,
        json!([
            {"op":"assess","id":a,"confidence":0.95,"reason":"box label matches"},
            {"op":"confirm","id":a}
        ]),
    );
    assert_eq!(t.item(&a).fields["confirm"], json!("confirmed"));
    // the creator may confirm on a review the owner wrote
    let b = t.create(&agent(), "asset", json!({"name":"Test saw","type":"tool"}));
    t.run(
        &t.owner(),
        json!([{"op":"update","id":b,"expected_version":t.v(&b),"set":{"review":{"confidence":0.95,"reason":"seen it"}}}]),
    );
    t.run(&agent(), json!([{"op":"confirm","id":b}]));
    // an agent's locate: source agent, confidence 0.8, not confirmed
    let pl = t.create(
        &t.owner(),
        "place",
        json!({"name":"Test shed","type":"building"}),
    );
    t.run(&agent(), json!([{"op":"locate","asset":a,"place":pl}]));
    let loc = t.computed(&a)["location"].clone();
    assert_eq!(loc["source"], json!("agent"), "{loc}");
    assert_eq!(loc["confirmed"], json!(false), "{loc}");
    // the owner's is manual and confirmed
    t.run(&t.owner(), json!([{"op":"locate","asset":a,"place":pl}]));
    let loc = t.computed(&a)["location"].clone();
    assert_eq!(loc["source"], json!("manual"), "{loc}");
    assert_eq!(loc["confirmed"], json!(true), "{loc}");
    // nor can an agent write a manual location reading by hand
    let r = t.refused(
        &agent(),
        json!([{"op":"create","kind":"reading","fields":{"asset":a,"meter":"@location",
            "place":pl,"source":{"type":"manual"}}}]),
    );
    assert!(mentions(&r, "AS-004"), "{:?}", r.problems);
}

/// FT-1023: a write with no agent name cannot show it is not the creator, so
/// it is stopped the same way (AS-011 is no longer skipped without a name).
#[test]
fn a_write_with_no_agent_name_does_not_vouch_for_an_asset() {
    let t = boot();
    let a = t.create(&agent(), "asset", json!({"name":"Test lamp","type":"tool"}));
    let nameless = Principal::mcp("", "s3");
    let r = t.refused(
        &nameless,
        json!([{"op":"assess","id":a,"confidence":0.95,"reason":"no name"}]),
    );
    assert!(mentions(&r, "AS-011"), "{:?}", r.problems);
}

/// FT-1023: a second name in the creator's own session is still the creator:
/// it cannot assess or confirm the asset either. Another session (another
/// agent) and the owner still can.
#[test]
fn an_agent_under_a_second_name_in_its_session_does_not_vouch_for_its_asset() {
    let t = boot();
    let a = t.create(&agent(), "asset", json!({"name":"Test vise","type":"tool"}));
    // the same session ("s1"), another name
    let second = Principal::mcp("claude-b", "s1");
    let r = t.refused(
        &second,
        json!([
            {"op":"assess","id":a,"confidence":0.95,"reason":"second name"},
            {"op":"confirm","id":a}
        ]),
    );
    assert!(mentions(&r, "AS-011"), "{:?}", r.problems);
    let r = t.refused(
        &second,
        json!([{"op":"assess","id":a,"confidence":0.5,"reason":"second name"}]),
    );
    assert!(mentions(&r, "AS-011"), "{:?}", r.problems);
    // nothing was written
    assert_ne!(t.item(&a).fields.get("confirm"), Some(&json!("confirmed")));
    // another session may, and so may the owner
    let other = Principal::mcp("claude-c", "s9");
    t.run(
        &other,
        json!([
            {"op":"assess","id":a,"confidence":0.95,"reason":"box label matches"},
            {"op":"confirm","id":a}
        ]),
    );
    assert_eq!(t.item(&a).fields["confirm"], json!("confirmed"));
    let b = t.create(
        &agent(),
        "asset",
        json!({"name":"Test clamp","type":"tool"}),
    );
    t.run(
        &t.owner(),
        json!([{"op":"update","id":b,"expected_version":t.v(&b),"set":{"review":{"confidence":0.95,"reason":"seen it"}}}]),
    );
    t.run(&second, json!([{"op":"confirm","id":b}]));
}

/// FT-958 review: an agent's own import is its own suggestion too, and
/// setting `import` by hand does not make it someone else's.
#[test]
fn an_agents_own_import_is_still_its_own() {
    let t = boot();
    let c = t.run(
        &agent(),
        json!([{"op":"import_asset","source":"ha","external_id":"x-2","fields":{"name":"Fake"}}]),
    );
    let a = t.created(&c);
    let r = t.refused(
        &agent(),
        json!([
            {"op":"assess","id":a,"confidence":0.95,"reason":"r"},
            {"op":"confirm","id":a}
        ]),
    );
    assert!(mentions(&r, "AS-011"), "{:?}", r.problems);
}

#[test]
fn asset_ops_use_plan_handles_for_an_item_made_in_the_same_plan() {
    // FT-959: one plan sets up an asset with a meter, a reading and a place
    let t = boot();
    let o = t.owner();
    let c = t.run(
        &o,
        json!([
            {"op":"create","kind":"asset","as":"$a","fields":{"name":"Handle car","type":"vehicle","confirm":"confirmed"}},
            {"op":"create","kind":"place","as":"$p","fields":{"name":"Handle garage","type":"building"}},
            {"op":"add_meter","asset":"$a","meter":"odometer","unit":"mi","kind":"counter"},
            {"op":"add_meter","asset":"$a","meter":"hours","unit":"h","kind":"counter"},
            {"op":"record_meter","asset":"$a","meter":"odometer","value":120},
            {"op":"locate","asset":"$a","place":"$p"}
        ]),
    );
    let ids: Vec<String> = c
        .created
        .iter()
        .map(|(id, _)| flynnos_items::ids::display(*id))
        .collect();
    assert_eq!(ids.len(), 4, "{ids:?}");
    let a = ids[0].clone();
    let p = ids[1].clone();
    let asset = t.item(&a);
    let defs = asset.fields["meter_defs"].as_array().unwrap();
    assert_eq!(defs.len(), 2, "both meters: {defs:?}");
    let odo = t.item(&ids[2]);
    assert_eq!(odo.fields["asset"], json!(a));
    assert_eq!(odo.fields["value"], json!(120));
    let loc = t.item(&ids[3]);
    assert_eq!(loc.fields["asset"], json!(a));
    assert_eq!(loc.fields["place"], json!(p));
}

#[test]
fn a_handle_that_is_not_an_asset_made_earlier_is_refused() {
    let t = boot();
    let r = t.refused(
        &t.owner(),
        json!([
            {"op":"add_meter","asset":"$nope","meter":"odometer","unit":"mi","kind":"counter"}
        ]),
    );
    assert!(!r.problems.is_empty());
}

#[test]
fn the_meters_registry_gives_the_shape_of_each_asset_op() {
    // FT-1019: one asset name on every op, and the shapes of the ops the
    // brief names without one
    let t = boot();
    let m = t.registry("@meters");
    for op in ["add_meter", "assess", "confirm", "ignore"] {
        assert_eq!(m["shapes"][op]["asset"], json!("AS-7"), "{op}: {m}");
    }
    assert!(m["shapes"]["note"].as_str().unwrap().contains("$handle"));
}

/// FT-1594: asset ops read an id as typed, and the reading stores it in its
/// canonical form (FT-940).
#[test]
fn asset_ops_take_ids_as_typed() {
    let t = boot();
    let a = t.kia();
    let typed = format!(" {} ", a.to_lowercase());
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"add_meter","id":typed,"name":"runtime","unit":"h","kind":"counter"}]),
    );
    let c = t.run(
        &o,
        json!([{"op":"record_meter","asset":typed,"meter":"odometer","value":12}]),
    );
    let r = t.created(&c);
    assert_eq!(t.item(&r).fields["asset"], json!(a));
    let c = t.run(
        &o,
        json!([{"op":"record_meter","asset":a,"meter":"odometer","value":10,"corrects":r.to_lowercase()}]),
    );
    assert_eq!(t.item(&t.created(&c)).fields["corrects"], json!(r));
}

#[test]
fn an_asset_takes_the_newer_types_and_tags() {
    let t = boot();
    let types = [
        "tv",
        "furniture",
        "trailer",
        "drone",
        "battery",
        "solar_panel",
        "other",
    ];
    for ty in types {
        let id = t.create(&agent(), "asset", json!({"name": ty, "type": ty}));
        assert_eq!(t.item(&id).fields["type"], json!(ty));
    }
    let id = t.create(
        &agent(),
        "asset",
        json!({"name": "Synthetic shelf", "tags": ["shop"]}),
    );
    t.run(&agent(), json!([{"op":"tag","id":id,"tags":["spare"]}]));
    assert_eq!(t.item(&id).fields["tags"], json!(["shop", "spare"]));
    t.run(&agent(), json!([{"op":"untag","id":id,"tags":["shop"]}]));
    assert_eq!(t.item(&id).fields["tags"], json!(["spare"]));
    // a type outside the list is still refused
    t.refused(
        &agent(),
        json!([{"op":"create","kind":"asset","fields":{"name":"x","type":"spaceship"}}]),
    );
}

#[test]
fn trailers_take_plate_and_tire_size_and_batteries_a_profile() {
    let t = boot();
    let a = agent();
    t.create(
        &a,
        "asset",
        json!({"name": "Test trailer", "type": "trailer", "plate": "SYNTH-1", "tire_size": "205/75R15"}),
    );
    t.create(
        &a,
        "asset",
        json!({"name": "Test pack", "type": "battery", "battery_profile": "synthetic 48 V"}),
    );
    for fields in [
        json!({"name": "x", "type": "trailer", "fuel": "diesel"}),
        json!({"name": "x", "type": "solar_panel", "battery_profile": "no"}),
        json!({"name": "x", "type": "battery", "plate": "SYNTH-2"}),
    ] {
        t.refused(&a, json!([{"op":"create","kind":"asset","fields":fields}]));
    }
}
