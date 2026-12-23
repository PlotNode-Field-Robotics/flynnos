//! Projects acceptance (GH #50, #237, F-041 #3): projects, stages and steps,
//! the needs and tracks links, automatic waiting, progress weighted by
//! effort, the CLU rules and the @roadmap registry, all through TRON over an
//! in-memory store with the tickets plugin beside it. Every value is synthetic.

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
}

fn boot() -> T {
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(NOON)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    T {
        tron,
        keys: std::cell::Cell::new(0),
    }
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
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
        format!("k-projects-{:06}", self.keys.get())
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

    fn create(&self, who: &Principal, kind: &str, fields: Value) -> String {
        let c = self.run(who, json!([{"op":"create","kind":kind,"fields":fields}]));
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
}

fn id_of(c: &Committed, i: usize) -> String {
    flynnos_items::ids::display(c.created[i].0)
}

/// One plan: a project, three stages (the third needs the first two), steps
/// with efforts, a ticket tracked by one step. Returns the ids in order:
/// PJ, ST a, ST b, ST c, SP a1, SP a2, SP b1, FT.
fn roadmap(t: &T) -> Vec<String> {
    let o = t.owner();
    let c = t.run(
        &o,
        json!([
            {"op":"create","kind":"project","as":"$p","fields":{"name":"Test rover"}},
            {"op":"create","kind":"stage","as":"$a","parent":"$p","fields":{"name":"Repo and CI","type":"software","status":"done"}},
            {"op":"create","kind":"stage","as":"$b","parent":"$p","fields":{"name":"Chassis","type":"hardware","status":"in_progress"}},
            {"op":"create","kind":"stage","as":"$c","parent":"$p","fields":{"name":"Drive firmware","type":"firmware","status":"ready","goal":"Motors turn","exit":["Spins both ways","Stops on loss of signal"]}},
            {"op":"create","kind":"step","as":"$a1","parent":"$a","fields":{"text":"Create the repo","done":true}},
            {"op":"create","kind":"step","as":"$a2","parent":"$a","fields":{"text":"Turn CI on","done":true,"effort":3}},
            {"op":"create","kind":"step","as":"$b1","parent":"$b","fields":{"text":"Cut the frame","effort":3}},
            {"op":"create","kind":"task","as":"$t","fields":{"subject":"Order aluminium"}},
            {"op":"depend","stage":"$c","on":"$a"},
            {"op":"depend","stage":"$c","on":"$b"},
            {"op":"track","step":"$b1","item":"$t"}
        ]),
    );
    (0..8).map(|i| id_of(&c, i)).collect()
}

fn effective(t: &T, id: &str) -> String {
    t.computed(id)["effective"].as_str().unwrap().to_owned()
}

#[test]
fn a_whole_roadmap_is_one_plan_and_one_apply() {
    let t = boot();
    let ids = roadmap(&t);
    assert_eq!(
        ids,
        [
            "PJ-1", "ST-1", "ST-2", "ST-3", "SP-1", "SP-2", "SP-3", "FT-1"
        ]
    );
    // defaults
    assert_eq!(t.item("PJ-1").fields["status"], "active");
    // the dependencies are links
    let c = t.computed("ST-3");
    assert_eq!(c["needs"], json!(["ST-1", "ST-2"]));
    assert_eq!(t.computed("ST-1")["needed_by"], json!(["ST-3"]));
    assert_eq!(c["steps_total"], 0);
}

#[test]
fn waiting_is_set_from_the_dependencies_and_never_stored() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    // ST-3 is ready, but ST-2 is still in progress
    assert_eq!(effective(&t, "ST-3"), "waiting");
    assert_eq!(t.computed("ST-3")["waiting_on"], json!(["ST-2"]));
    assert_eq!(t.item("ST-3").fields["status"], "ready");
    // the others show what is stored
    assert_eq!(effective(&t, "ST-1"), "done");
    assert_eq!(effective(&t, "ST-2"), "in_progress");
    // ST-2 done: ST-3 is ready again, with no write to ST-3
    let v3 = t.item("ST-3").version;
    t.run(
        &o,
        json!([{"op":"update","id":"ST-2","expected_version":t.v("ST-2"),"set":{"status":"done"}}]),
    );
    assert_eq!(effective(&t, "ST-3"), "ready");
    assert_eq!(t.item("ST-3").version, v3);
    // deferred and blocked are never turned into waiting
    t.run(
        &o,
        json!([{"op":"update","id":"ST-2","expected_version":t.v("ST-2"),"set":{"status":"blocked","blocked_note":"no aluminium"}}]),
    );
    assert_eq!(effective(&t, "ST-2"), "blocked");
    assert_eq!(effective(&t, "ST-3"), "waiting");
    // waiting cannot be stored
    let r = t.refused(
        &o,
        json!([{"op":"update","id":"ST-3","expected_version":t.v("ST-3"),"set":{"status":"waiting"}}]),
    );
    assert!(mentions(&r, "status"), "{:?}", r.problems);
}

#[test]
fn progress_is_the_finished_effort_of_the_steps() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    // ST-1: two steps done, efforts 1 and 3
    let c = t.computed("ST-1");
    assert_eq!(c["progress"], json!(1.0));
    assert_eq!(
        (c["steps_done"].clone(), c["steps_total"].clone()),
        (json!(2), json!(2))
    );
    assert_eq!(c["effort_total"], 4);
    // ST-2: one step of effort 3 tracking an open ticket
    let c = t.computed("ST-2");
    assert_eq!(c["progress"], json!(0.0));
    assert_eq!(t.computed("SP-3")["finished"], false);
    assert_eq!(t.computed("SP-3")["tracks"], json!(["FT-1"]));
    // add a done step of effort 1: 1 of 4
    t.run(
        &o,
        json!([{"op":"create","kind":"step","parent":"ST-2","fields":{"text":"Order bolts","done":true}}]),
    );
    assert_eq!(t.computed("ST-2")["progress"], json!(0.25));
    // closing the ticket finishes the tracking step: 4 of 4
    t.run(
        &o,
        json!([{"op":"close","id":"FT-1","expected_version":t.v("FT-1")}]),
    );
    assert_eq!(t.computed("SP-3")["finished"], true);
    let c = t.computed("ST-2");
    assert_eq!(c["progress"], json!(1.0));
    assert_eq!(c["steps_done"], 2);
    // a tracked ticket wins over a hand-set done flag
    t.run(
        &o,
        json!([{"op":"reopen","id":"FT-1","expected_version":t.v("FT-1")},
               {"op":"update","id":"SP-3","expected_version":t.v("SP-3"),"set":{"done":true}}]),
    );
    assert_eq!(t.computed("SP-3")["finished"], false);
    // a stage with no steps has its own effort and no progress
    assert_eq!(t.computed("ST-3")["effort_total"], 1);
    // the project adds it up: 2 stages of steps, 5 of 8 effort... steps 2+?
    let p = t.computed("PJ-1");
    assert_eq!(p["steps_total"], 4);
    // FT-1012: the number says what it counts
    let b = &p["progress_basis"];
    assert!(b["effort_total"].as_i64().unwrap() >= 4, "{b}");
    assert!(b["rule"].as_str().unwrap().contains("effort"), "{b}");
    assert_eq!(t.computed("ST-1")["progress_basis"]["effort_total"], 4);
}

#[test]
fn a_dependency_loop_is_refused_even_across_two_ops() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    let r = t.refused(&o, json!([{"op":"depend","stage":"ST-1","on":"ST-3"}]));
    assert!(
        codes(&r).contains(&"cycle") || r.lead == Some("cycle"),
        "{:?} {:?}",
        r.problems,
        r.lead
    );
    let r = t.refused(
        &o,
        json!([{"op":"depend","stage":"ST-1","on":"ST-2"},{"op":"depend","stage":"ST-2","on":"ST-1"}]),
    );
    assert!(
        codes(&r).contains(&"cycle") || r.lead == Some("cycle"),
        "{:?} {:?}",
        r.problems,
        r.lead
    );
    // a stage cannot need itself
    t.refused(&o, json!([{"op":"depend","stage":"ST-1","on":"ST-1"}]));
}

#[test]
fn undepend_and_untrack_remove_the_links() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    t.run(&o, json!([{"op":"undepend","stage":"ST-3","on":"ST-2"}]));
    assert_eq!(t.computed("ST-3")["needs"], json!(["ST-1"]));
    assert_eq!(effective(&t, "ST-3"), "ready");
    t.run(&o, json!([{"op":"untrack","step":"SP-3","item":"FT-1"}]));
    assert_eq!(t.computed("SP-3")["tracks"], json!([]));
}

#[test]
fn a_dependency_stays_inside_one_project() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    let c = t.run(
        &o,
        json!([
            {"op":"create","kind":"project","as":"$q","fields":{"name":"Other"}},
            {"op":"create","kind":"stage","parent":"$q","fields":{"name":"Elsewhere"}}
        ]),
    );
    let (q, s) = (id_of(&c, 0), id_of(&c, 1));
    assert_eq!((q.as_str(), s.as_str()), ("PJ-2", "ST-4"));
    let r = t.refused(&o, json!([{"op":"depend","stage":"ST-3","on":"ST-4"}]));
    assert!(mentions(&r, "PJ-002"), "{:?}", r.problems);
    // a dependency on a step is refused
    let r = t.refused(
        &o,
        json!([{"op":"link","from":"ST-3","type":"needs","to":"SP-1"}]),
    );
    assert!(mentions(&r, "PJ-002"), "{:?}", r.problems);
    // moving a needed stage to another project is refused too
    let r = t.refused(
        &o,
        json!([{"op":"move","id":"ST-1","expected_version":t.v("ST-1"),"parent":"PJ-2"}]),
    );
    assert!(mentions(&r, "PJ-002"), "{:?}", r.problems);
}

#[test]
fn only_a_stage_needs() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    // a step or a ticket cannot need a stage by a plain link
    for from in ["SP-1", "FT-1"] {
        let r = t.refused(
            &o,
            json!([{"op":"link","from":from,"type":"needs","to":"ST-1"}]),
        );
        assert!(mentions(&r, "PJ-002"), "{from}: {:?}", r.problems);
    }
}

#[test]
fn a_stage_without_steps_weighs_its_own_effort() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    // ST-3 has no steps, effort 1, ready: 0 of 1. ST-1 is 4 of 4, ST-2 is 0 of 3.
    assert_eq!(t.computed("ST-3")["progress"], json!(0.0));
    assert_eq!(t.computed("PJ-1")["progress"], json!(0.5));
    // marked done it is whole
    t.run(
        &o,
        json!([{"op":"update","id":"ST-3","expected_version":t.v("ST-3"),"set":{"status":"done"}}]),
    );
    assert_eq!(t.computed("ST-3")["progress"], json!(1.0));
    assert_eq!(t.computed("PJ-1")["progress"], json!(0.625));
}

#[test]
fn only_a_step_tracks() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    let r = t.refused(
        &o,
        json!([{"op":"link","from":"ST-1","type":"tracks","to":"FT-1"}]),
    );
    assert!(mentions(&r, "PJ-003"), "{:?}", r.problems);
    // a step may track anything that has an id: ticket, asset, article
    let r = t.refused(&o, json!([{"op":"track","step":"SP-1","item":"SP-1"}]));
    assert!(mentions(&r, "itself"), "{:?}", r.problems);
    // FT-948: never a stage, step, project or device
    for bad in ["ST-1", "SP-2", "PJ-1", "DV-13", "st-1"] {
        let r = t.refused(&o, json!([{"op":"track","step":"SP-1","item":bad}]));
        assert!(mentions(&r, "tracks a ticket"), "{bad}: {:?}", r.problems);
    }
}

#[test]
fn the_tree_stays_whole() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    // a stage with live steps cannot be voided alone
    let r = t.refused(
        &o,
        json!([{"op":"void","id":"ST-2","expected_version":t.v("ST-2")}]),
    );
    assert!(mentions(&r, "PJ-001"), "{:?}", r.problems);
    // with its steps, in one plan, it can (and its needs go with it)
    t.run(
        &o,
        json!([{"op":"void","id":"SP-3","expected_version":t.v("SP-3")},
               {"op":"void","id":"ST-2","expected_version":t.v("ST-2")}]),
    );
    assert_eq!(t.computed("ST-3")["needs"], json!(["ST-1"]));
    assert_eq!(effective(&t, "ST-3"), "ready");
}

#[test]
fn a_stale_edit_is_a_conflict() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    let old = t.v("ST-2");
    t.run(
        &o,
        json!([{"op":"update","id":"ST-2","expected_version":old,"set":{"goal":"A frame"}}]),
    );
    let r = t.refused(
        &o,
        json!([{"op":"update","id":"ST-2","expected_version":old,"set":{"goal":"Other"}}]),
    );
    assert!(!r.problems.is_empty());
}

#[test]
fn a_blank_name_and_a_bad_type_are_refused() {
    let t = boot();
    let o = t.owner();
    t.refused(
        &o,
        json!([{"op":"create","kind":"project","fields":{"name":"  "}}]),
    );
    t.run(
        &o,
        json!([{"op":"create","kind":"project","fields":{"name":"P"}}]),
    );
    t.refused(&o, json!([{"op":"create","kind":"stage","parent":"PJ-1","fields":{"name":"S","type":"plumbing"}}]));
    // a stage lives under a project, a step under a stage
    t.refused(
        &o,
        json!([{"op":"create","kind":"step","parent":"PJ-1","fields":{"text":"x"}}]),
    );
    t.refused(
        &o,
        json!([{"op":"create","kind":"stage","fields":{"name":"loose"}}]),
    );
}

#[test]
fn an_agent_may_edit_a_roadmap() {
    let t = boot();
    roadmap(&t);
    t.run(
        &agent(),
        json!([{"op":"create","kind":"step","as":"$s","parent":"ST-3","fields":{"text":"Write the motor driver"}},
               {"op":"track","step":"$s","item":"FT-1"}]),
    );
    assert_eq!(t.computed("ST-3")["steps_total"], 1);
}

#[test]
fn the_roadmap_registry_has_everything_the_lens_draws() {
    let t = boot();
    roadmap(&t);
    let r = t.registry("@roadmap");
    assert_eq!(r["count"], 1);
    let p = &r["projects"][0];
    assert_eq!(p["name"], "Test rover");
    let stages = p["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 3);
    assert_eq!(stages[2]["effective"], "waiting");
    assert_eq!(stages[2]["needs"], json!(["ST-1", "ST-2"]));
    assert_eq!(stages[2]["exit"].as_array().unwrap().len(), 2);
    assert_eq!(stages[1]["steps"][0]["tracks"][0]["id"], "FT-1");
    assert_eq!(
        stages[1]["steps"][0]["tracks"][0]["title"],
        "Order aluminium"
    );
    assert_eq!(stages[0]["type"], "software");
    assert_eq!(stages[1]["type"], "hardware");
    assert_eq!(stages[2]["type"], "firmware");
    // flow order: `order` beats the number
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"update","id":"ST-1","expected_version":t.v("ST-1"),"set":{"order":50}}]),
    );
    let r = t.registry("@roadmap");
    let names: Vec<&str> = r["projects"][0]["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["ST-2", "ST-3", "ST-1"]);
}

#[test]
fn the_roadmap_registry_leaves_out_default_valued_keys() {
    // FT-952: no dropped:false, tracks:[], blocked_note:null
    let t = boot();
    roadmap(&t);
    let r = t.registry("@roadmap");
    let text = r.to_string();
    assert!(!text.contains("\"blocked_note\":null"), "{text}");
    assert!(!text.contains("\"dropped\":false"), "{text}");
    assert!(!text.contains("\"tracks\":[]"), "{text}");
    for stage in r["projects"][0]["stages"].as_array().unwrap() {
        assert!(stage.get("blocked_note").is_none(), "{stage}");
        for step in stage["steps"].as_array().into_iter().flatten() {
            assert!(step.get("dropped").is_none(), "{step}");
        }
    }
    // a key with a real value stays
    let steps = &r["projects"][0]["stages"][1]["steps"][0];
    assert_eq!(steps["tracks"][0]["id"], "FT-1");
}

#[test]
fn the_roadmap_has_a_stages_only_shape_and_a_per_project_read() {
    // FT-952: @roadmap/stages and @roadmap/PJ-n/stages leave the steps out
    let t = boot();
    roadmap(&t);
    let full = t.registry("@roadmap");
    let pj = full["projects"][0]["id"].as_str().unwrap().to_owned();
    for name in [
        "@roadmap/stages".to_owned(),
        format!("@roadmap/{pj}/stages"),
    ] {
        let r = t.registry(&name);
        assert_eq!(r["count"], 1, "{name}");
        let stages = r["projects"][0]["stages"].as_array().unwrap();
        assert_eq!(stages.len(), 3, "{name}");
        for st in stages {
            assert!(st.get("steps").is_none(), "{name}: {st}");
            assert!(st.get("steps_total").is_some(), "{name}: {st}");
        }
    }
    // @roadmap/PJ-n is one project, with its steps
    let one = t.registry(&format!("@roadmap/{pj}"));
    assert_eq!(one["count"], 1);
    assert!(one["projects"][0]["stages"][1].get("steps").is_some());
}

#[test]
fn the_roadmap_kinds_stay_out_of_the_ticket_lists() {
    let t = boot();
    roadmap(&t);
    let schema = t.tron.reader().schema().clone();
    assert!(!schema.listed("project"));
    assert!(!schema.listed("stage"));
    assert!(!schema.listed("step"));
}

#[test]
fn the_ticket_plugin_still_reads_its_own_tickets() {
    let t = boot();
    roadmap(&t);
    // the idea id space and the roadmap id space do not clash
    let id = t.create(&t.owner(), "task", json!({"subject":"Another"}));
    assert_eq!(id, "FT-2");
}

#[test]
fn the_flynnos_seed_plan_applies_in_one_go() {
    let seed: Value = serde_json::from_str(include_str!(
        "../../../docs/design/roadmap-flynnos-seed.json"
    ))
    .unwrap();
    let t = boot();
    let c = t.run(&t.owner(), seed["ops"].clone());
    assert_eq!(id_of(&c, 0), "PJ-1");
    let r = t.registry("@roadmap");
    let stages = r["projects"][0]["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 12);
    assert_eq!(stages[0]["effective"], "done");
    assert_eq!(stages[0]["progress"], json!(1.0));
    // the human view needs Stage 1 (done), so it is not waiting
    assert_eq!(stages[2]["effective"], "in_progress");
    // later stages are in design, not waiting: waiting is only for ready ones
    assert_eq!(stages[6]["effective"], "in_design");
    assert_eq!(stages[11]["effective"], "deferred");
}

#[test]
fn a_step_whose_ticket_was_dropped_leaves_the_progress_math() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    // ST-2 has SP-3 (effort 3, tracks FT-1). Add a done step of effort 1.
    t.run(
        &o,
        json!([{"op":"create","kind":"step","parent":"ST-2","fields":{"text":"Order bolts","done":true}}]),
    );
    assert_eq!(t.computed("ST-2")["progress"], json!(0.25));
    // FT-1 closed as won't-do: SP-3 is dropped, only the done step is left
    t.run(
        &o,
        json!([{"op":"close","id":"FT-1","expected_version":t.v("FT-1"),"resolution":"wont_do"}]),
    );
    assert_eq!(t.computed("SP-3")["dropped"], true);
    assert_eq!(t.computed("SP-3")["finished"], false);
    let c = t.computed("ST-2");
    assert_eq!(c["progress"], json!(1.0));
    assert_eq!(
        (c["steps_done"].clone(), c["steps_total"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(c["effort_total"], 1);
    // the roadmap says so too
    let r = t.registry("@roadmap");
    let step = &r["projects"][0]["stages"][1]["steps"][0];
    assert_eq!(step["dropped"], true);
}

#[test]
fn a_stage_of_only_dropped_steps_weighs_like_a_stage_without_steps() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"close","id":"FT-1","expected_version":t.v("FT-1"),"resolution":"obsolete"}]),
    );
    // ST-2 (in progress) has only SP-3, now dropped: its own effort (1), not done
    let c = t.computed("ST-2");
    assert_eq!(c["steps_total"], 0);
    assert_eq!(c["effort_total"], 1);
    assert_eq!(c["progress"], json!(0.0));
    t.run(
        &o,
        json!([{"op":"update","id":"ST-2","expected_version":t.v("ST-2"),"set":{"status":"done"}}]),
    );
    assert_eq!(t.computed("ST-2")["progress"], json!(1.0));
}

#[test]
fn a_ticket_closed_as_done_still_finishes_its_step() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"close","id":"FT-1","expected_version":t.v("FT-1"),"resolution":"done"}]),
    );
    assert_eq!(t.computed("SP-3")["finished"], true);
    assert_eq!(t.computed("SP-3")["dropped"], false);
}

/// FT-1012: a step done by hand that tracks an open ticket, and a stage that
/// needs a deferred stage, are accepted with a warning each.
#[test]
fn a_hand_done_tracking_step_and_a_need_on_a_deferred_stage_warn() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    let p = t
        .tron
        .plan(
            &o,
            &json!([
                {"op":"create","kind":"step","as":"$s","parent":"ST-2","fields":{"text":"Paint it","done":true}},
                {"op":"create","kind":"task","as":"$t","fields":{"subject":"Buy paint"}},
                {"op":"track","step":"$s","item":"$t"}
            ]),
            None,
        )
        .unwrap();
    let w = format!("{:?}", p.planned.warnings);
    assert!(w.contains("PJ-004"), "{w}");
    let p = t
        .tron
        .plan(
            &o,
            &json!([
                {"op":"create","kind":"stage","as":"$d","parent":"PJ-1","fields":{"name":"Later","status":"deferred"}},
                {"op":"create","kind":"stage","as":"$n","parent":"PJ-1","fields":{"name":"Next"}},
                {"op":"depend","stage":"$n","on":"$d"}
            ]),
            None,
        )
        .unwrap();
    let w = format!("{:?}", p.planned.warnings);
    assert!(w.contains("PJ-005"), "{w}");
}

/// FT-1592: `dropped` is computed, so a filter on it finds the dropped step.
#[test]
fn the_dropped_filter_finds_the_dropped_step() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"close","id":"FT-1","expected_version":t.v("FT-1"),"resolution":"wont_do"}]),
    );
    let schema = t.tron.reader().schema().clone();
    let q = flynnos_items::query::Where::parse(
        &*schema,
        &json!({"kinds":["step"],"filter":{"dropped":true}}),
        "/q",
        flynnos_items::query::State::Any,
    )
    .unwrap();
    let found: Vec<String> = t.tron.reader().read(|v, now| {
        q.select_in(&*schema, v, now)
            .into_iter()
            .map(|(id, _)| flynnos_items::ids::display(id))
            .collect()
    });
    assert_eq!(found, ["SP-3"]);
}

/// FT-1594: an id as typed names the same stage (FT-940).
#[test]
fn depend_takes_an_id_as_typed() {
    let t = boot();
    roadmap(&t);
    let o = t.owner();
    t.run(&o, json!([{"op":"depend","stage":"st-2","on":" st-1 "}]));
    assert_eq!(t.computed("ST-2")["needs"], json!(["ST-1"]));
}
