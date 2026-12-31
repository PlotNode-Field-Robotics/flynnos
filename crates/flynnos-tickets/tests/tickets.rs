//! WP-4 acceptance (tickets-spec §4, §10 WP-4, §11): every kind's status
//! flow, lanes, computed fields, quick capture, categories, tags and the
//! CLU interplay, all through TRON over an in-memory store. Every value is
//! synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::model::ItemState;
use flynnos_items::plan::Refused;
use flynnos_items::store::{Committed, CounterRng};
use flynnos_tickets::computed::{self, DAY_MS, days_from_civil};
use flynnos_tickets::kinds::{self, Group};
use flynnos_tron::{ApplyErr, Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

/// 2026-12-05T12:00Z.
fn noon() -> i64 {
    days_from_civil(2026, 12, 5) * DAY_MS + 12 * 3_600_000
}

struct T {
    tron: Tron<MemStore>,
    clock: Arc<ManualClock>,
    keys: std::cell::Cell<u32>,
}

fn boot() -> T {
    let clock = Arc::new(ManualClock::new(noon()));
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(computed::utc_day())).unwrap();
    // maintenance tickets are about assets (TK-003)
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    let plugins = b.build();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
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
        clock,
        keys: std::cell::Cell::new(0),
    }
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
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
        format!("k-test-{:06}", self.keys.get())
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
        let mut op = json!({"op":"create","kind":kind,"fields":fields});
        if kind == "maintenance" {
            op["links"] = json!([{"type":"about","to": self.asset()}]);
        }
        let c = self.run(who, json!([op]));
        flynnos_items::ids::display(c.created[0].0)
    }

    /// A test asset for maintenance tickets to be about (made once).
    fn asset(&self) -> String {
        let have = self.tron.reader().read(|v, _| {
            v.items
                .values()
                .find(|i| i.kind == "asset")
                .map(|i| flynnos_items::ids::display(i.id))
        });
        have.unwrap_or_else(|| {
            let c = self.run(
                &agent(),
                json!([{"op":"create","kind":"asset","fields":{"name":"Test pump"}}]),
            );
            flynnos_items::ids::display(c.created[0].0)
        })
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

    fn status(&self, id: &str) -> String {
        self.item(id).fields["status"].as_str().unwrap().to_owned()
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

fn codes(r: &Refused) -> Vec<&'static str> {
    r.problems.iter().map(|p| p.code).collect()
}

/// FT-769: a reopen in the plan goes back to the status set earlier in the
/// same plan, and a close where after a reopen where is done again.
#[test]
fn ft769_reopen_and_where_dedupe_follow_the_plan() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "task", json!({"subject":"ft769 one","status":"todo"}));
    t.run(
        &a,
        json!([
            {"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"doing"}},
            {"op":"close","id":id},
            {"op":"reopen","id":id}
        ]),
    );
    assert_eq!(t.status(&id), "doing");
    assert!(t.item(&id).closed.is_none());
    let w = json!({"filter":{"subject":"ft769 one"}});
    t.run(
        &a,
        json!([
            {"op":"close","where":w},
            {"op":"reopen","where":{"filter":{"subject":"ft769 one"},"state":"any"}},
            {"op":"close","where":w}
        ]),
    );
    assert!(
        t.item(&id).closed.is_some(),
        "the last close is not dropped"
    );
}

fn has_rule(r: &Refused, rule: &str) -> bool {
    r.problems
        .iter()
        .any(|p| p.message.contains(rule) || p.fix.as_deref().is_some_and(|f| f.contains(rule)))
        || format!("{:?}", r.problems).contains(rule)
}

// ------------------------------------------------------------ status flows

#[test]
fn every_kind_walks_its_status_flow() {
    let t = boot();
    let agent_p = agent();
    let owner_p = t.owner();
    for d in kinds::KINDS {
        // an unanswered question is finished only by the owner (F-026)
        let a = if d.name == "question" {
            &owner_p
        } else {
            &agent_p
        };
        let id = t.create(
            a,
            d.name,
            json!({"subject": format!("a {} to walk", d.name)}),
        );
        let it = t.item(&id);
        assert_eq!(it.fields["status"], json!(d.first()), "{}", d.name);
        assert_eq!(it.fields["category"], json!("unsorted"));
        // every open status by update; waiting ones need waiting_on
        for (st, g) in d.statuses.iter().filter(|(_, g)| !g.finished()) {
            if t.status(&id) == *st {
                continue;
            }
            let mut set = json!({"status": st});
            if *g == Group::Waiting {
                set["waiting_on"] = json!("part");
            }
            t.run(
                a,
                json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":set}]),
            );
            assert_eq!(t.status(&id), *st, "{}", d.name);
            assert_eq!(
                t.computed(&id)["group"],
                json!(g.as_str()),
                "{} {st}",
                d.name
            );
        }
        // a finished status is never set by update (TK-001)
        let done = d.first_in(Group::Done).unwrap();
        let r = t.refused(
            a,
            json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":done}}]),
        );
        assert!(has_rule(&r, "TK-001"), "{}: {:?}", d.name, r.problems);
        // close picks the first done status and resolution done
        let before = t.status(&id);
        t.run(
            a,
            json!([{"op":"close","id":id,"expected_version":t.v(&id)}]),
        );
        let it = t.item(&id);
        assert_eq!(it.fields["status"], json!(done), "{}", d.name);
        assert_eq!(
            it.closed.as_ref().unwrap().resolution.as_deref(),
            Some("done")
        );
        // reopen goes back to the status before the close, or to the open
        // status when that one was a wait (FT-623)
        t.run(
            a,
            json!([{"op":"reopen","id":id,"expected_version":t.v(&id)}]),
        );
        let back = if d.group_of(&before) == Some(Group::Waiting) {
            d.open_status()
        } else {
            before.as_str()
        };
        assert_eq!(t.status(&id), back, "{}", d.name);
        assert!(t.item(&id).closed.is_none());
        // every finished status by name, with its resolution
        for (st, g) in d.statuses.iter().filter(|(_, g)| g.finished()) {
            t.run(
                a,
                json!([{"op":"close","id":id,"expected_version":t.v(&id),"status":st}]),
            );
            let it = t.item(&id);
            assert_eq!(it.fields["status"], json!(st));
            let res = it.closed.as_ref().unwrap().resolution.clone().unwrap();
            if *g == Group::Done {
                assert_eq!(res, "done");
            } else {
                assert_eq!(res, "wont_do");
            }
            t.run(
                a,
                json!([{"op":"reopen","id":id,"expected_version":t.v(&id)}]),
            );
        }
        // a canceled resolution lands in the first canceled status
        t.run(
            a,
            json!([{"op":"close","id":id,"expected_version":t.v(&id),"resolution":"obsolete"}]),
        );
        assert_eq!(t.status(&id), d.first_in(Group::Canceled).unwrap());
    }
}

#[test]
fn closing_a_bug_picks_fixed_and_done() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "bug", json!({"subject":"crash on save"}));
    t.run(
        &a,
        json!([{"op":"close","id":id,"expected_version":t.v(&id)}]),
    );
    let it = t.item(&id);
    assert_eq!(it.fields["status"], json!("fixed"));
    assert_eq!(it.closed.unwrap().resolution.as_deref(), Some("done"));
    // a resolution that does not fit the named status is refused
    let id2 = t.create(&a, "bug", json!({"subject":"another crash"}));
    let r = t.refused(
        &a,
        json!([{"op":"close","id":id2,"expected_version":t.v(&id2),"status":"wont_fix","resolution":"done"}]),
    );
    assert_eq!(codes(&r), ["invalid_argument"]);
    assert_eq!(r.problems[0].path, "/ops/0/resolution");
    let r = t.refused(
        &a,
        json!([{"op":"close","id":id2,"expected_version":t.v(&id2),"status":"fixing"}]),
    );
    assert_eq!(r.problems[0].path, "/ops/0/status");
}

#[test]
fn waiting_needs_waiting_on() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "task", json!({"subject":"order brackets"}));
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"waiting"}}]),
    );
    assert_eq!(codes(&r), ["illegal_state"]);
    assert!(has_rule(&r, "TK-002"));
    // FT-554: the fix names waiting_on with a pasteable example
    let fix = r.problems[0].fix.as_deref().unwrap_or_default();
    assert!(
        fix.contains(r#""set":{"status":"waiting","waiting_on":"owner"}"#),
        "{fix}"
    );
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"waiting","waiting_on":"part"}}]),
    );
    // unsetting it while still waiting is refused too
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"unset":["waiting_on"]}]),
    );
    assert!(has_rule(&r, "TK-002"));
}

#[test]
fn maintenance_needs_an_asset() {
    let t = boot();
    let a = agent();
    // TK-003 is enforced: refused, with the fix
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"maintenance","fields":{"subject":"oil change"}}]),
    );
    assert!(has_rule(&r, "TK-003"), "{:?}", r.problems);
    assert!(format!("{:?}", r.problems).contains("about"));
    // a kind change into maintenance needs the link in the same batch
    let task = t.create(&a, "task", json!({"subject":"pump noise"}));
    let r = t.refused(
        &a,
        json!([{"op":"update","id":task,"expected_version":t.v(&task),"set":{"kind":"maintenance"}}]),
    );
    assert!(has_rule(&r, "TK-003"), "{:?}", r.problems);
    let asset = t.asset();
    t.run(
        &a,
        json!([
            {"op":"update","id":task,"expected_version":t.v(&task),"set":{"kind":"maintenance"}},
            {"op":"link","from":task,"type":"about","to":asset}
        ]),
    );
    // with the link it is fine, and the asset's log lists it
    let m = t.create(&a, "maintenance", json!({"subject":"oil change"}));
    assert_eq!(t.item(&m).kind, "maintenance");
    // a link to something that is not an asset does not count
    let pl = t.create(&a, "place", json!({"name":"Test shed"}));
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"maintenance","fields":{"subject":"roof"},"links":[{"type":"about","to":pl}]}]),
    );
    assert!(has_rule(&r, "TK-003"), "{:?}", r.problems);
}

#[test]
fn an_idea_cannot_be_a_parent_and_promotes_in_place() {
    let t = boot();
    let a = agent();
    let idea = t.create(&a, "idea", json!({"subject":"solar shed light"}));
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"task","parent":idea,"fields":{"subject":"child"}}]),
    );
    assert_eq!(codes(&r), ["invalid_argument"]);
    // promote: a kind change keeps the FT number and the group
    t.run(
        &a,
        json!([{"op":"update","id":idea,"expected_version":t.v(&idea),"set":{"kind":"build"}}]),
    );
    let it = t.item(&idea);
    assert_eq!(it.kind, "build");
    assert_eq!(it.fields["status"], json!("backlog"));
    // and an exploring idea becomes a doing build
    let i2 = t.create(&a, "idea", json!({"subject":"wind gauge"}));
    t.run(
        &a,
        json!([{"op":"update","id":i2,"expected_version":t.v(&i2),"set":{"status":"exploring"}}]),
    );
    t.run(
        &a,
        json!([{"op":"update","id":i2,"expected_version":t.v(&i2),"set":{"kind":"task"}}]),
    );
    assert_eq!(t.status(&i2), "doing");
}

// ------------------------------------------------------------------ lanes

/// FT-975: `waiting_on` that names the owner with a note, or as `flynn`,
/// still puts the ticket in needs_flynn and the brief's list.
#[test]
fn owner_with_a_note_needs_flynn() {
    let t = boot();
    let a = agent();
    let lane = |id: &str| t.computed(id)["lane"].clone();
    let note = t.create(
        &a,
        "task",
        json!({"subject":"three picks","status":"waiting","waiting_on":"owner: three yes/no picks"}),
    );
    let name = t.create(
        &a,
        "idea",
        json!({"subject":"his call","waiting_on":"Flynn"}),
    );
    let other = t.create(
        &a,
        "task",
        json!({"subject":"bot","status":"waiting","waiting_on":"flynnos-bot"}),
    );
    assert_eq!(lane(&note), json!("needs_flynn"));
    assert_eq!(lane(&name), json!("needs_flynn"));
    assert_eq!(lane(&other), json!("blocked_waiting"));
    let schema = t.tron.reader().schema().clone();
    let b = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["needs_flynn_total"], json!(2));
}

/// FT-2022: a parked idea is put off, so it does not wait on the owner even
/// when `waiting_on` names him. Unparking it brings it back.
#[test]
fn a_parked_idea_does_not_wait_on_the_owner() {
    let t = boot();
    let a = agent();
    let lane = |id: &str| t.computed(id)["lane"].clone();
    let parked = t.create(
        &a,
        "idea",
        json!({"subject":"maybe some day","status":"parked","waiting_on":"owner: whether to build it"}),
    );
    let live = t.create(
        &a,
        "idea",
        json!({"subject":"pick one","status":"exploring","waiting_on":"owner: pick one"}),
    );
    let task = t.create(
        &a,
        "task",
        json!({"subject":"plug it in","status":"waiting","waiting_on":"owner: plug it in"}),
    );
    assert_eq!(lane(&parked), json!("blocked_waiting"));
    assert_eq!(lane(&live), json!("needs_flynn"));
    assert_eq!(lane(&task), json!("needs_flynn"));
    let schema = t.tron.reader().schema().clone();
    let count = || {
        t.tron
            .reader()
            .read(|v, now| schema.brief(v, now, 10, None))["needs_flynn_total"]
            .clone()
    };
    assert_eq!(count(), json!(2));
    // the writer is told, at create and at update
    let warned = |ops: Value| {
        t.tron
            .plan(&a, &ops, None)
            .unwrap()
            .planned
            .warnings
            .iter()
            .any(|w| w.code == "parked_not_waiting")
    };
    assert!(warned(
        json!([{"op":"create","kind":"idea","fields":{"subject":"another","status":"parked","waiting_on":"Flynn"}}])
    ));
    assert!(warned(
        json!([{"op":"update","id":parked,"expected_version":t.v(&parked),"set":{"priority":"low"}}])
    ));
    assert!(!warned(
        json!([{"op":"update","id":parked,"expected_version":t.v(&parked),"set":{"waiting_on":"later: after the roof"}}])
    ));
    // unparking leaves a waiting status, so the planner drops `waiting_on`:
    // the idea waits on him again only when it names him again
    t.run(
        &a,
        json!([{"op":"update","id":parked,"expected_version":t.v(&parked),"set":{"status":"exploring"}}]),
    );
    assert_eq!(lane(&parked), json!("in_progress"));
    assert_eq!(count(), json!(2));
    t.run(
        &a,
        json!([{"op":"update","id":parked,"expected_version":t.v(&parked),"set":{"waiting_on":"owner: build it?"}}]),
    );
    assert_eq!(lane(&parked), json!("needs_flynn"));
    assert_eq!(count(), json!(3));
    // a ticket being worked on that names him still waits on him
    let doing = t.create(
        &a,
        "task",
        json!({"subject":"half done","status":"doing","waiting_on":"owner: one photo"}),
    );
    assert_eq!(lane(&doing), json!("needs_flynn"));
    assert_eq!(count(), json!(4));
}

/// FT-2022: one decision, one count. A ticket waiting only on an asked
/// question is not listed beside the question.
#[test]
fn an_ask_counts_once() {
    let t = boot();
    let a = agent();
    let lane = |id: &str| t.computed(id)["lane"].clone();
    let task = t.create(&a, "task", json!({"subject":"fit it","status":"doing"}));
    let c = t.run(
        &a,
        json!([{"op":"ask","on":[task],"subject":"Which screws?","choices":["a","b"]}]),
    );
    let q = flynnos_items::ids::display(c.created[0].0);
    assert_eq!(lane(&q), json!("needs_flynn"));
    assert_eq!(lane(&task), json!("blocked_waiting"));
    let schema = t.tron.reader().schema().clone();
    let b = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["needs_flynn_total"], json!(1));
    // a note of its own is something else to do
    t.run(
        &a,
        json!([{"op":"update","id":task,"expected_version":t.v(&task),"set":{"waiting_on":"owner: plug it in"}}]),
    );
    assert_eq!(lane(&task), json!("needs_flynn"));
}

/// A ticket set aside by its status, or due far ahead, is not on the owner;
/// once its wait ends it is again.
#[test]
fn set_aside_and_far_off_tickets_do_not_wait_on_the_owner() {
    let t = boot();
    let a = agent();
    let lane = |id: &str| t.computed(id)["lane"].clone();
    let total = || {
        let schema = t.tron.reader().schema().clone();
        t.tron
            .reader()
            .read(|v, now| schema.brief(v, now, 10, None))["needs_flynn_total"]
            .clone()
    };
    let backlog = t.create(
        &a,
        "task",
        json!({"subject":"some day","status":"backlog","waiting_on":"owner: his time"}),
    );
    let far = t.create(
        &a,
        "task",
        json!({"subject":"renew it","status":"waiting","waiting_on":"owner","due":"2999-01-01"}),
    );
    let ended = t.create(
        &a,
        "task",
        json!({"subject":"renewed","status":"waiting","waiting_on":"owner","due":"2000-01-01"}),
    );
    assert_eq!(lane(&backlog), json!("ideas"));
    assert_eq!(lane(&far), json!("blocked_waiting"));
    assert_eq!(lane(&ended), json!("needs_flynn"));
    assert_eq!(total(), json!(1));
    // taken up again, or its date brought near, it waits on him
    t.run(
        &a,
        json!([{"op":"update","id":backlog,"expected_version":t.v(&backlog),"set":{"status":"doing","waiting_on":"owner: his time"}}]),
    );
    t.run(
        &a,
        json!([{"op":"update","id":far,"expected_version":t.v(&far),"set":{"due":"2000-01-01"}}]),
    );
    assert_eq!(lane(&backlog), json!("needs_flynn"));
    assert_eq!(lane(&far), json!("needs_flynn"));
    assert_eq!(total(), json!(3));
}

/// FT-2022: "Not now". A future `start` puts a ticket off: it does not wait
/// on the owner until that day, then it does again.
#[test]
fn a_ticket_put_off_does_not_wait_on_the_owner_yet() {
    let t = boot();
    let a = agent();
    let lane = |id: &str| t.computed(id)["lane"].clone();
    let task = t.create(
        &a,
        "task",
        json!({"subject":"plug it in","status":"waiting","waiting_on":"owner","start":"2999-01-01"}),
    );
    let due_again = t.create(
        &a,
        "task",
        json!({"subject":"tap allow","status":"waiting","waiting_on":"owner","start":"2000-01-01"}),
    );
    assert_eq!(lane(&task), json!("blocked_waiting"));
    assert_eq!(lane(&due_again), json!("needs_flynn"));
    let schema = t.tron.reader().schema().clone();
    let b = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["needs_flynn_total"], json!(1));
    t.run(
        &a,
        json!([{"op":"update","id":task,"expected_version":t.v(&task),"unset":["start"]}]),
    );
    assert_eq!(lane(&task), json!("needs_flynn"));
    // the bell's own write, on a ticket and on an asked question: the row and
    // the count both leave the brief, which the Portal digest reads
    let o = t.owner();
    let q = t.create(&a, "question", json!({"subject":"which colour?"}));
    t.run(
        &o,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"status":"asked","waiting_on":"owner"}}]),
    );
    let total = || {
        t.tron
            .reader()
            .read(|v, now| schema.brief(v, now, 10, None))["needs_flynn_total"]
            .clone()
    };
    assert_eq!(total(), json!(3));
    for id in [&task, &q] {
        t.run(
            &o,
            json!([{"op":"update","id":id,"expected_version":t.v(id),"set":{"start":"2999-01-01"}}]),
        );
    }
    assert_eq!(total(), json!(1));
}

#[test]
fn lanes_follow_section_11() {
    let t = boot();
    let a = agent();
    let lane = |id: &str| t.computed(id)["lane"].clone();
    let idea = t.create(&a, "idea", json!({"subject":"an idea"}));
    let backlog = t.create(&a, "task", json!({"subject":"later"}));
    let todo = t.create(&a, "task", json!({"subject":"next","status":"todo"}));
    let doing = t.create(&a, "bug", json!({"subject":"fixing it","status":"fixing"}));
    let part = t.create(
        &a,
        "maintenance",
        json!({"subject":"pump","status":"waiting_parts","waiting_on":"part"}),
    );
    let mine = t.create(
        &a,
        "task",
        json!({"subject":"needs a call","status":"waiting","waiting_on":"owner"}),
    );
    // an asked question, as ask makes it
    let asked = {
        let c = t.run(
            &a,
            json!([{"op":"ask","fields":{"subject":"which panel?","choices":["a","b"]}}]),
        );
        flynnos_items::ids::display(c.created[0].0)
    };
    assert_eq!(t.status(&asked), "asked");
    let blocked = t.create(&a, "chore", json!({"subject":"after the pump"}));
    t.run(
        &a,
        json!([{"op":"link","from":todo,"type":"blocks","to":blocked}]),
    );
    // waiting on the owner beats a blocker
    t.run(
        &a,
        json!([{"op":"link","from":todo,"type":"blocks","to":mine}]),
    );
    let closed = t.create(&a, "errand", json!({"subject":"post office"}));
    t.run(
        &a,
        json!([{"op":"close","id":closed,"expected_version":t.v(&closed)}]),
    );
    assert_eq!(lane(&idea), json!("ideas"));
    assert_eq!(lane(&backlog), json!("ideas"));
    assert_eq!(lane(&todo), json!("todo"));
    assert_eq!(lane(&doing), json!("in_progress"));
    assert_eq!(lane(&part), json!("blocked_waiting"));
    assert_eq!(lane(&mine), json!("needs_flynn"));
    assert_eq!(lane(&asked), json!("needs_flynn"));
    assert_eq!(lane(&blocked), json!("blocked_waiting"));
    assert_eq!(lane(&closed), json!("done"));
    // closing the blocker frees the chore into To do
    t.run(
        &a,
        json!([{"op":"close","id":todo,"expected_version":t.v(&todo)}]),
    );
    assert_eq!(lane(&blocked), json!("todo"));
    // a voided ticket is in no lane
    t.run(
        &a,
        json!([{"op":"void","id":idea,"expected_version":t.v(&idea)}]),
    );
    assert_eq!(lane(&idea), Value::Null);
    // the brief lists what needs Flynn, with a question's choices
    let schema = t.tron.reader().schema().clone();
    let b = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["needs_flynn_total"], json!(2));
    let q = b["needs_flynn"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!(asked))
        .unwrap();
    assert_eq!(q["choices"], json!(["a", "b"]));
}

#[test]
fn ready_overdue_due_soon_and_urgency() {
    let t = boot();
    let a = agent();
    let ready = t.create(&a, "task", json!({"subject":"ready","status":"todo"}));
    let later = t.create(
        &a,
        "task",
        json!({"subject":"starts later","status":"todo","start":"2026-12-07"}),
    );
    let blocker = t.create(&a, "task", json!({"subject":"blocker","status":"todo"}));
    let blocked = t.create(&a, "task", json!({"subject":"blocked","status":"todo"}));
    t.run(
        &a,
        json!([{"op":"link","from":blocker,"type":"blocks","to":blocked}]),
    );
    assert_eq!(t.computed(&ready)["ready"], json!(true));
    assert_eq!(t.computed(&later)["ready"], json!(false));
    assert_eq!(t.computed(&blocked)["ready"], json!(false));
    // a backlog task is not ready
    let bl = t.create(&a, "task", json!({"subject":"backlog"}));
    assert_eq!(t.computed(&bl)["ready"], json!(false));
    // the start passes
    t.clock.advance(2 * DAY_MS);
    assert_eq!(t.computed(&later)["ready"], json!(true));

    // due today is not overdue; due yesterday is
    let today = t.create(&a, "task", json!({"subject":"today","due":"2026-12-07"}));
    let past = t.create(&a, "task", json!({"subject":"past","due":"2026-12-06"}));
    let soon = t.create(&a, "task", json!({"subject":"soon","due":"2026-12-09"}));
    let far = t.create(&a, "task", json!({"subject":"far","due":"2027-03-01"}));
    let at = t.create(
        &a,
        "task",
        json!({"subject":"an hour ago","due":"2026-12-07T11:00Z"}),
    );
    assert_eq!(t.computed(&today)["overdue"], json!(false));
    assert_eq!(t.computed(&today)["due_soon"], json!(true));
    assert_eq!(t.computed(&past)["overdue"], json!(true));
    assert_eq!(t.computed(&past)["due_soon"], json!(false));
    assert_eq!(t.computed(&soon)["due_soon"], json!(true));
    assert_eq!(t.computed(&far)["due_soon"], json!(false));
    assert_eq!(t.computed(&at)["overdue"], json!(true));
    // urgency: overdue beats due soon beats far; blocking adds, blocked takes
    let u = |id: &str| t.computed(id)["urgency"].as_f64().unwrap();
    assert!(u(&past) > u(&soon), "{} {}", u(&past), u(&soon));
    assert!(u(&soon) > u(&far));
    assert!(u(&blocker) > u(&ready));
    assert!(u(&blocked) < u(&ready));
    let idea = t.create(&a, "idea", json!({"subject":"idea"}));
    assert!(u(&idea) < u(&bl));
    let urgent = t.create(&a, "task", json!({"subject":"urgent","priority":"urgent"}));
    assert!(u(&urgent) > u(&bl));
    // a closed ticket is neither overdue nor urgent
    t.run(
        &a,
        json!([{"op":"close","id":past,"expected_version":t.v(&past)}]),
    );
    assert_eq!(t.computed(&past)["overdue"], json!(false));
    assert_eq!(u(&past), 0.0);
}

/// FT-888: priority dominates the urgency order. An urgent active epic
/// outranks a normal backlog epic that blocks another ticket, and a high
/// active ticket outranks a low one that blocks.
#[test]
fn priority_dominates_urgency() {
    let t = boot();
    let a = agent();
    let u = |id: &str| t.computed(id)["urgency"].as_f64().unwrap();
    let urgent = t.create(
        &a,
        "epic",
        json!({"subject":"urgent active","priority":"urgent","status":"active"}),
    );
    let normal = t.create(
        &a,
        "epic",
        json!({"subject":"normal backlog","priority":"normal"}),
    );
    let high = t.create(
        &a,
        "task",
        json!({"subject":"high doing","priority":"high","status":"doing"}),
    );
    let low = t.create(
        &a,
        "task",
        json!({"subject":"low backlog","priority":"low"}),
    );
    let other = t.create(&a, "task", json!({"subject":"blocked one"}));
    let other2 = t.create(&a, "task", json!({"subject":"blocked two"}));
    t.run(
        &a,
        json!([
            {"op":"link","from":normal,"type":"blocks","to":other},
            {"op":"link","from":low,"type":"blocks","to":other2}
        ]),
    );
    assert!(u(&urgent) > u(&normal), "{} {}", u(&urgent), u(&normal));
    assert!(u(&high) > u(&low), "{} {}", u(&high), u(&low));
    // a high backlog ticket still outranks a normal one that blocks
    let high_backlog = t.create(&a, "bug", json!({"subject":"high bug","priority":"high"}));
    assert!(u(&high_backlog) > u(&normal));
}

// ---------------------------------------------------------------- capture

#[test]
fn capture_200_ideas_in_one_call() {
    let t = boot();
    let a = agent();
    let ops: Vec<Value> = (0..200)
        .map(|i| json!({"op":"capture","subject":format!("idea number {i}")}))
        .collect();
    let key = "k-capture-200";
    let done = t.tron.apply_inline(&a, &json!(ops), key).unwrap();
    let Done::Applied(ok) = done else {
        panic!("{done:?}")
    };
    assert_eq!(ok.committed.created.len(), 200);
    assert!(ok.committed.created.iter().all(|(_, k)| k == "idea"));
    let first = flynnos_items::ids::display(ok.committed.created[0].0);
    assert_eq!(first, "FT-1");
    assert_eq!(t.status(&first), "new");
    // the same key and request replays, writing nothing more
    match t.tron.apply_inline(&a, &json!(ops), key).unwrap() {
        Done::Replay { rc, .. } => assert_eq!(rc, ok.committed.no),
        other => panic!("{other:?}"),
    }
    let count = t
        .tron
        .reader()
        .read(|v, _| v.items.values().filter(|i| i.kind == "idea").count());
    assert_eq!(count, 200);
    // creates of the capture kind as create ops count the same
    let ops: Vec<Value> = (0..60)
        .map(|i| json!({"op":"create","kind":"idea","fields":{"subject":format!("more {i}")}}))
        .collect();
    let done = t
        .tron
        .apply_inline(&a, &json!(ops), "k-capture-60")
        .unwrap();
    assert!(matches!(done, Done::Applied(_)));
    // 201 is over the limit
    let ops: Vec<Value> = (0..201)
        .map(|i| json!({"op":"capture","subject":format!("x {i}")}))
        .collect();
    assert!(matches!(
        t.tron.apply_inline(&a, &json!(ops), "k-capture-201"),
        Err(ApplyErr::Refused(_))
    ));
}

#[test]
fn apply_without_a_plan_takes_only_merge_safe_ops() {
    let t = boot();
    let a = agent();
    let task = t.create(&a, "task", json!({"subject":"a task"}));
    let refused = |ops: Value| match t.tron.apply_inline(&a, &ops, &t.key()) {
        Err(ApplyErr::Refused(r)) => r,
        other => panic!("{ops}: {other:?}"),
    };
    // an update that is not one guarded field set (an unset, no version, a
    // second op), a non-idea create, a create with more than the subject, a
    // versioned tag: all need plan then apply
    for ops in [
        json!([{"op":"update","id":task,"expected_version":t.v(&task),"unset":["priority"]}]),
        json!([{"op":"update","id":task,"set":{"priority":"high"}}]),
        json!([{"op":"update","id":task,"expected_version":t.v(&task),"set":{"priority":"high"}},{"op":"capture","subject":"x"}]),
        json!([{"op":"update","targets":{(task.clone()):t.v(&task)},"set":{"priority":"high"}}]),
        json!([{"op":"create","kind":"task","fields":{"subject":"x"}}]),
        json!([{"op":"create","kind":"idea","fields":{"subject":"x","body":"more"}}]),
        json!([{"op":"create","kind":"idea","as":"$i","fields":{"subject":"x"}}]),
        json!([{"op":"tag","id":task,"expected_version":t.v(&task),"tags":["x"]}]),
        // a close with no version (one with a version goes inline, FT-946)
        json!([{"op":"close","id":task}]),
        json!([{"op":"void","id":task,"expected_version":t.v(&task)}]),
    ] {
        let r = refused(ops.clone());
        assert_eq!(codes(&r)[0], "not_supported", "{ops}");
    }
    // a capture, a tag by id and an untag in one call
    let done = t
        .tron
        .apply_inline(
            &a,
            &json!([{"op":"capture","subject":"quick"},{"op":"tag","id":task,"tags":["garage"]}]),
            &t.key(),
        )
        .unwrap();
    assert!(matches!(done, Done::Applied(_)));
    assert_eq!(t.item(&task).fields["tags"], json!(["garage"]));
    // reason: recorded on a capture (shown in the item's history) and on a tag
    let done = t
        .tron
        .apply_inline(
            &a,
            &json!([{"op":"capture","subject":"why","reason":"because"}]),
            &t.key(),
        )
        .unwrap();
    assert!(matches!(done, Done::Applied(_)));
    let seen = t.tron.reader().read(|v, _| {
        let (id, it) = v
            .items
            .iter()
            .find(|(_, it)| it.fields["subject"] == json!("why"))
            .unwrap();
        let rc = it.history.last().unwrap().meta.rc;
        flynnos_items::store::reasons_of(&v.journal[&rc].blob, *id)
    });
    assert_eq!(seen, vec!["because"]);
    let done = t
        .tron
        .apply_inline(
            &a,
            &json!([{"op":"tag","id":task,"tags":["shed"],"reason":"sorting"}]),
            &t.key(),
        )
        .unwrap();
    assert!(matches!(done, Done::Applied(_)));
    // a comment beside a merge-safe op rides in its batch (FT-467)
    let done = t
        .tron
        .apply_inline(
            &a,
            &json!([{"op":"capture","subject":"x"},{"op":"comment","id":task,"body":"hi"}]),
            &t.key(),
        )
        .unwrap();
    let Done::Applied(ok) = done else {
        panic!("not applied")
    };
    assert_eq!(ok.ops, 2);
    assert_eq!(ok.committed.created.len(), 1);
    // a capture record, a comment, the journal record and the seal
    assert_eq!(ok.committed.count, 4);
    // a comment on an item that does not exist names it, at its op
    let r =
        refused(json!([{"op":"capture","subject":"x"},{"op":"comment","id":"FT-999","body":"hi"}]));
    assert_eq!(codes(&r), ["not_found"]);
    assert_eq!(r.problems[0].path, "/ops/1/id");
    let done = t
        .tron
        .apply_inline(
            &a,
            &json!([{"op":"comment","id":task,"body":"first"},{"op":"comment","id":task,"body":"second"}]),
            &t.key(),
        )
        .unwrap();
    assert!(matches!(done, Done::Applied(_)));
    let n = t.tron.reader().read(|v, _| {
        let id = flynnos_items::plan::parse_id(&*t.tron.reader().schema().clone(), &task).unwrap();
        v.comments.get(&id).map_or(0, Vec::len)
    });
    // the one that rode with the capture, and these two
    assert_eq!(n, 3);
}

/// FT-343: one guarded field update is planned and committed in one call,
/// under every guard plan then apply has (here the version check).
#[test]
fn ft343_one_guarded_update_applies_in_one_call() {
    let t = boot();
    let a = agent();
    let task = t.create(&a, "task", json!({"subject":"a task"}));
    let v = t.v(&task);
    let ops = json!([{"op":"update","id":task,"expected_version":v,"set":{"priority":"high"},"reason":"bump"}]);
    let done = t.tron.apply_inline(&a, &ops, &t.key()).unwrap();
    assert!(matches!(done, Done::Applied(_)));
    assert_eq!(t.item(&task).fields["priority"], json!("high"));
    // the version it was sent at is stale now and the field overlaps: a
    // conflict, and nothing is written
    let before = t.item(&task).version;
    let again = json!([{"op":"update","id":task,"expected_version":v,"set":{"priority":"high"}}]);
    match t.tron.apply_inline(&a, &again, &t.key()) {
        Err(ApplyErr::Refused(r)) => assert!(!r.conflicts.is_empty(), "{:?}", r.problems),
        other => panic!("{other:?}"),
    }
    assert_eq!(t.item(&task).version, before);
}

// ------------------------------------------------- plan ergonomics (FT-336)

fn closed_with(t: &T, id: &str) -> Option<Option<String>> {
    t.item(id).closed.map(|c| c.resolution)
}

/// FT-338: null clears an optional field like unset does, and a ticket that
/// stops waiting stops waiting on anything.
#[test]
fn ft338_null_clears_a_field_and_leaving_waiting_clears_waiting_on() {
    let t = boot();
    let a = agent();
    let id = t.create(
        &a,
        "task",
        json!({"subject":"order brackets","body":"for the shed"}),
    );
    // null on an optional field is an unset
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"body":null}}]),
    );
    assert!(t.item(&id).fields.get("body").is_none());
    // a required field cannot be cleared
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"subject":null}}]),
    );
    assert_eq!(codes(&r), ["invalid_argument"]);
    assert!(
        r.problems[0].message.contains("required"),
        "{:?}",
        r.problems
    );
    // waiting needs waiting_on, so clearing it while waiting is still refused
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"waiting","waiting_on":"part"}}]),
    );
    assert_eq!(t.item(&id).fields["waiting_on"], json!("part"));
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"waiting_on":null}}]),
    );
    assert!(has_rule(&r, "TK-002"), "{:?}", r.problems);
    // moving off waiting clears it, with nothing else sent
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"doing"}}]),
    );
    assert_eq!(t.status(&id), "doing");
    assert!(t.item(&id).fields.get("waiting_on").is_none());
    // an explicit waiting_on in the same update is the caller's word
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"todo","waiting_on":"weather"}}]),
    );
    assert_eq!(t.item(&id).fields["waiting_on"], json!("weather"));
    // a null together with the status change is fine
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"waiting","waiting_on":"part"}}]),
    );
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"todo","waiting_on":null}}]),
    );
    assert!(t.item(&id).fields.get("waiting_on").is_none());
    // closing a waiting ticket clears it too
    let w = t.create(
        &a,
        "task",
        json!({"subject":"wait","status":"waiting","waiting_on":"weather"}),
    );
    t.run(
        &a,
        json!([{"op":"close","id":w,"expected_version":t.v(&w)}]),
    );
    assert_eq!(t.status(&w), "done");
    assert!(t.item(&w).fields.get("waiting_on").is_none());
}

/// FT-380: moving status off waiting clears waiting_on, so a concurrent change
/// to waiting_on must conflict instead of being cleared unseen.
#[test]
fn ft380_a_concurrent_waiting_on_change_conflicts_with_the_auto_clear() {
    let t = boot();
    let a = agent();
    let id = t.create(
        &a,
        "task",
        json!({"subject":"wait","status":"waiting","waiting_on":"part"}),
    );
    let v = t.v(&id);
    let p1 = t
        .tron
        .plan(
            &a,
            &json!([{"op":"update","id":id,"expected_version":v,"set":{"waiting_on":"weather"}}]),
            None,
        )
        .unwrap();
    let p2 = t
        .tron
        .plan(
            &a,
            &json!([{"op":"update","id":id,"expected_version":v,"set":{"status":"doing"}}]),
            None,
        )
        .unwrap();
    assert!(matches!(
        t.tron.apply(&a, p1.n, &t.key()),
        Ok(Done::Applied(_))
    ));
    let r = t.tron.apply(&a, p2.n, &t.key());
    assert!(!matches!(r, Ok(Done::Applied(_))), "{r:?}");
    assert_eq!(t.status(&id), "waiting");
    assert_eq!(t.item(&id).fields["waiting_on"], json!("weather"));
}

/// FT-339: a capture may carry body, tags and a parent, in a plan and in
/// apply's direct ops.
#[test]
fn ft339_capture_takes_body_tags_and_parent() {
    let t = boot();
    let a = agent();
    let parent = t.create(&a, "task", json!({"subject":"shed"}));
    let pn = flynnos_items::plan::parse_id(&*t.tron.reader().schema().clone(), &parent).unwrap();
    let done = t
        .tron
        .apply_inline(
            &a,
            &json!([{"op":"capture","subject":"light over the door","body":"needs a longer cable","tags":["shed"],"parent":parent}]),
            &t.key(),
        )
        .unwrap();
    let Done::Applied(ok) = done else {
        panic!("{done:?}")
    };
    let id = flynnos_items::ids::display(ok.committed.created[0].0);
    let it = t.item(&id);
    assert_eq!(it.kind, "idea");
    assert_eq!(it.fields["body"], json!("needs a longer cable"));
    assert_eq!(it.fields["tags"], json!(["shed"]));
    assert_eq!(it.parent, Some(pn));
    // the parent must exist
    match t.tron.apply_inline(
        &a,
        &json!([{"op":"capture","subject":"orphan","parent":"FT-999"}]),
        &t.key(),
    ) {
        Err(ApplyErr::Refused(r)) => assert_eq!(codes(&r), ["not_found"], "{:?}", r.problems),
        other => panic!("{other:?}"),
    }
    // fields beyond the capture extras (body, tags, category, priority) are
    // refused, and an explicit create with more than the subject needs a plan
    match t.tron.apply_inline(
        &a,
        &json!([{"op":"capture","subject":"x","status":"parked"}]),
        &t.key(),
    ) {
        Err(ApplyErr::Refused(r)) => assert_eq!(codes(&r), ["invalid_argument"]),
        other => panic!("{other:?}"),
    }
    match t.tron.apply_inline(
        &a,
        &json!([{"op":"create","kind":"idea","fields":{"subject":"x","body":"more"}}]),
        &t.key(),
    ) {
        Err(ApplyErr::Refused(r)) => assert_eq!(codes(&r), ["not_supported"]),
        other => panic!("{other:?}"),
    }
    // in a plan, the normal parent rules apply: no handle, no closed parent
    let r = t.refused(&a, json!([{"op":"capture","subject":"x","parent":"$p"}]));
    assert_eq!(codes(&r), ["invalid_argument"]);
    t.run(
        &a,
        json!([{"op":"close","id":parent,"expected_version":t.v(&parent)}]),
    );
    let r = t.refused(
        &a,
        json!([{"op":"capture","subject":"late","parent":parent}]),
    );
    assert_eq!(codes(&r), ["illegal_state"], "{:?}", r.problems);
    // a capture with a body is still one new idea in a plan
    let c = t.run(
        &a,
        json!([{"op":"capture","subject":"planned","body":"b","tags":["x"]}]),
    );
    assert_eq!(c.created.len(), 1);
}

/// FT-1665 (was FT-344): a plan of only a comment is taken and applied.
#[test]
fn ft1665_a_plan_of_only_a_comment_is_applied() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "task", json!({"subject":"a task"}));
    let c = t.run(&a, json!([{"op":"comment","id":id,"body":"seen"}]));
    assert!(c.created.is_empty() && c.touched.is_empty());
    let n = t.tron.reader().read(|v, _| {
        let id = flynnos_items::plan::parse_id(&*t.tron.reader().schema().clone(), &id).unwrap();
        v.comments.get(&id).map_or(0, Vec::len)
    });
    assert_eq!(n, 1);
}

/// FT-346: an already-fixed issue is logged in one plan.
#[test]
fn ft346_create_closed_and_edit_what_the_plan_created() {
    let t = boot();
    let a = agent();
    // (a) a closed status closes it on creation
    let c = t.run(
        &a,
        json!([{"op":"create","kind":"task","fields":{"subject":"fixed typo","status":"done"}}]),
    );
    let id = flynnos_items::ids::display(c.created[0].0);
    assert_eq!(t.status(&id), "done");
    assert_eq!(closed_with(&t, &id), Some(Some("done".into())));
    // (a) a resolution does too, beside fields or inside them
    let c = t.run(
        &a,
        json!([
            {"op":"create","kind":"task","resolution":"wont_do","fields":{"subject":"not doing"}},
            {"op":"create","kind":"task","fields":{"subject":"a dupe","resolution":"obsolete"}}
        ]),
    );
    for (n, res) in [(0, "wont_do"), (1, "obsolete")] {
        let id = flynnos_items::ids::display(c.created[n].0);
        assert_eq!(t.status(&id), "canceled", "{id}");
        assert_eq!(closed_with(&t, &id), Some(Some(res.into())), "{id}");
    }
    // an open status with no resolution stays open
    let c = t.run(
        &a,
        json!([{"op":"create","kind":"task","fields":{"subject":"still open","status":"doing"}}]),
    );
    let open = flynnos_items::ids::display(c.created[0].0);
    assert_eq!(closed_with(&t, &open), None);
    // a resolution that does not fit the status is refused
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"task","resolution":"done","fields":{"subject":"x","status":"doing"}}]),
    );
    assert_eq!(codes(&r), ["invalid_argument"], "{:?}", r.problems);
    // (b) later ops may update, tag and close a $handle the plan made, with
    // no version
    let c = t.run(
        &a,
        json!([
            {"op":"create","kind":"task","as":"$b","fields":{"subject":"plan bug"}},
            {"op":"update","id":"$b","set":{"body":"cause found"}},
            {"op":"tag","id":"$b","tags":["bug"]},
            {"op":"close","id":"$b","resolution":"done"}
        ]),
    );
    assert_eq!(c.created.len(), 1);
    let b = flynnos_items::ids::display(c.created[0].0);
    let it = t.item(&b);
    assert_eq!(it.fields["body"], json!("cause found"));
    assert_eq!(it.fields["tags"], json!(["bug"]));
    assert_eq!(t.status(&b), "done");
    assert_eq!(closed_with(&t, &b), Some(Some("done".into())));
    // a version for a new item is refused: it has none
    let r = t.refused(
        &a,
        json!([
            {"op":"create","kind":"task","as":"$b","fields":{"subject":"x"}},
            {"op":"close","id":"$b","expected_version":"v:1"}
        ]),
    );
    assert_eq!(codes(&r), ["invalid_argument"]);
    // a closed new item still takes tags, like any closed item
    let c = t.run(
        &a,
        json!([
            {"op":"create","kind":"task","as":"$c","fields":{"subject":"fixed already","status":"done"}},
            {"op":"tag","id":"$c","tags":["late"]}
        ]),
    );
    let late = flynnos_items::ids::display(c.created[0].0);
    assert_eq!(t.item(&late).fields["tags"], json!(["late"]));
    assert_eq!(t.status(&late), "done");
    // an undefined handle, and a change after the close, are refused
    let r = t.refused(&a, json!([{"op":"close","id":"$nope"}]));
    assert!(
        r.problems[0].message.contains("not defined"),
        "{:?}",
        r.problems
    );
    let r = t.refused(
        &a,
        json!([
            {"op":"create","kind":"task","as":"$b","fields":{"subject":"x"}},
            {"op":"close","id":"$b"},
            {"op":"update","id":"$b","set":{"body":"late"}}
        ]),
    );
    assert_eq!(codes(&r), ["illegal_state"], "{:?}", r.problems);
    // the new item's fields are checked like any update
    let r = t.refused(
        &a,
        json!([
            {"op":"create","kind":"task","as":"$b","fields":{"subject":"x"}},
            {"op":"update","id":"$b","set":{"priority":"never"}}
        ]),
    );
    assert_eq!(codes(&r), ["invalid_argument"]);
}

/// FT-371: tag takes add and remove, the names history shows.
#[test]
fn ft371_tag_takes_add_and_remove() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "task", json!({"subject":"tag me"}));
    let tags = |t: &T| t.item(&id).fields.get("tags").cloned();
    t.run(&a, json!([{"op":"tag","id":id,"add":["a","b"]}]));
    assert_eq!(tags(&t), Some(json!(["a", "b"])));
    t.run(&a, json!([{"op":"tag","id":id,"add":["c"],"remove":["a"]}]));
    assert_eq!(tags(&t), Some(json!(["b", "c"])));
    // remove alone takes tags off
    t.run(&a, json!([{"op":"tag","id":id,"remove":["b"]}]));
    assert_eq!(tags(&t), Some(json!(["c"])));
    // the old names still work, and an untag op takes remove for its tags
    t.run(&a, json!([{"op":"tag","id":id,"tags":["d"],"untag":["c"]}]));
    assert_eq!(tags(&t), Some(json!(["d"])));
    t.run(&a, json!([{"op":"untag","id":id,"remove":["d"]}]));
    assert!(tags(&t).is_none_or(|v| v == json!([])));
    // one spelling at a time
    let r = t.refused(&a, json!([{"op":"tag","id":id,"tags":["x"],"add":["y"]}]));
    assert_eq!(codes(&r), ["invalid_argument"], "{:?}", r.problems);
    let r = t.refused(&a, json!([{"op":"untag","id":id,"add":["y"]}]));
    assert!(
        codes(&r).iter().all(|c| *c == "invalid_argument"),
        "{:?}",
        r.problems
    );
    // and tag with nothing to add or remove is still refused
    let r = t.refused(&a, json!([{"op":"tag","id":id}]));
    assert_eq!(codes(&r), ["invalid_argument"]);
    // apply's direct ops take the aliases too
    let done = t
        .tron
        .apply_inline(
            &a,
            &json!([{"op":"tag","id":id,"add":["direct"]}]),
            &t.key(),
        )
        .unwrap();
    assert!(matches!(done, Done::Applied(_)));
    assert_eq!(tags(&t), Some(json!(["direct"])));
}

// ------------------------------------------------------------- categories

#[test]
fn categories_two_levels_top_level_owner_only() {
    let t = boot();
    let a = agent();
    let o = t.owner();
    // an agent cannot add an area
    let r = t.refused(
        &a,
        json!([{"op":"add_category","code":"home","label":"Home"}]),
    );
    assert_eq!(codes(&r), ["not_permitted"]);
    assert!(has_rule(&r, "TK-010"));
    // the owner can; then the agent adds a second level under it
    t.run(
        &o,
        json!([{"op":"add_category","code":"home","label":"Home"}]),
    );
    t.run(
        &a,
        json!([{"op":"add_category","code":"solar","parent":"home","label":"Solar"}]),
    );
    // a sub under a missing area is refused
    let r = t.refused(
        &a,
        json!([{"op":"add_category","code":"vehicles.truck","label":"Truck"}]),
    );
    assert!(has_rule(&r, "TK-011"), "{:?}", r.problems);
    // the same code twice is refused (by the op, and by TK-012 for a raw create)
    let r = t.refused(
        &a,
        json!([{"op":"add_category","code":"home.solar","label":"Again"}]),
    );
    assert_eq!(codes(&r), ["illegal_state"]);
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"category","fields":{"code":"home.solar","label":"Again"}}]),
    );
    assert!(has_rule(&r, "TK-012"), "{:?}", r.problems);
    // tickets take a live category, or unsorted
    let id = t.create(
        &a,
        "task",
        json!({"subject":"panel wash","category":"home.solar"}),
    );
    assert_eq!(t.item(&id).fields["category"], json!("home.solar"));
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"task","fields":{"subject":"x","category":"garden"}}]),
    );
    assert!(has_rule(&r, "TK-005"));
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"task","fields":{"subject":"x","category":"Not A Code"}}]),
    );
    assert_eq!(codes(&r), ["invalid_argument"]);
    // the registry lists both, and who added the second level
    let reg = t.registry("@categories");
    let cats = reg["categories"].as_array().unwrap();
    assert_eq!(cats.len(), 2);
    let solar = cats
        .iter()
        .find(|c| c["code"] == json!("home.solar"))
        .unwrap();
    assert_eq!(solar["parent"], json!("home"));
    assert_eq!(solar["added_by"], json!("claude"));
    assert_eq!(solar["open"], json!(1));
    assert!(cats.iter().find(|c| c["code"] == json!("home")).unwrap()["added_by"].is_null());
    // the brief lists the agent's addition
    let schema = t.tron.reader().schema().clone();
    let b = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["categories_added"][0]["code"], json!("home.solar"));
    // since a marker after the addition, it is no longer new
    let marker = t.tron.reader().read(|v, _| v.last_seq);
    let b = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, Some(marker)));
    assert!(b.get("categories_added").is_none());
    // a code never changes; a label may
    let cat = solar["id"].as_str().unwrap().to_owned();
    let r = t.refused(
        &o,
        json!([{"op":"update","id":cat,"expected_version":t.v(&cat),"set":{"code":"home.sun"}}]),
    );
    assert!(has_rule(&r, "TK-013"));
    t.run(
        &a,
        json!([{"op":"update","id":cat,"expected_version":t.v(&cat),"set":{"label":"Solar power"}}]),
    );
    // archived: no new tickets, the old one keeps it and can still be edited
    t.run(&a, json!([{"op":"archive_category","code":"home.solar"}]));
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"task","fields":{"subject":"x","category":"home.solar"}}]),
    );
    assert!(has_rule(&r, "TK-005"));
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"priority":"high"}}]),
    );
    // categories are not tickets: find without kinds and brief skip them
    assert!(!t.tron.reader().schema().listed("category"));
}

#[test]
fn archiving_an_area_is_the_owners_and_takes_its_subs() {
    let t = boot();
    let a = agent();
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"add_category","code":"vehicles","label":"Vehicles"},
               {"op":"add_category","code":"garden","label":"Garden"}]),
    );
    t.run(
        &a,
        json!([{"op":"add_category","code":"vehicles.truck","label":"Truck"},
               {"op":"add_category","code":"vehicles.trailer","label":"Trailer"}]),
    );
    // an agent may archive a sub, never an area (TK-014), by op or by update
    t.run(
        &a,
        json!([{"op":"archive_category","code":"vehicles.trailer"}]),
    );
    let r = t.refused(&a, json!([{"op":"archive_category","code":"garden"}]));
    assert_eq!(codes(&r), ["not_permitted"]);
    assert!(has_rule(&r, "TK-014"));
    let reg = t.registry("@categories");
    let garden = reg["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == json!("garden"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = t.refused(
        &a,
        json!([{"op":"update","id":garden,"expected_version":t.v(&garden),"set":{"archived":true},"reason":"unused"}]),
    );
    assert!(has_rule(&r, "TK-014"));
    // the owner archives the area: its live subs go with it, in one step
    let c = t.run(&o, json!([{"op":"archive_category","code":"vehicles"}]));
    assert_eq!(c.touched.len(), 2);
    let reg = t.registry("@categories");
    for c in reg["categories"].as_array().unwrap() {
        let code = c["code"].as_str().unwrap();
        assert_eq!(
            c["archived"] == json!(true),
            code.starts_with("vehicles"),
            "{code}"
        );
    }
    // an agent cannot unarchive the area either
    let veh = reg["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == json!("vehicles"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = t.refused(
        &a,
        json!([{"op":"update","id":veh,"expected_version":t.v(&veh),"set":{"archived":false},"reason":"needed"}]),
    );
    assert!(has_rule(&r, "TK-014"));
    // a raw update that archives only the area flags its live subs
    t.run(
        &o,
        json!([{"op":"add_category","code":"tools","label":"Tools"}]),
    );
    t.run(
        &a,
        json!([{"op":"add_category","code":"tools.saws","label":"Saws"}]),
    );
    let reg = t.registry("@categories");
    let tools = reg["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == json!("tools"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    t.run(
        &o,
        json!([{"op":"update","id":tools,"expected_version":t.v(&tools),"set":{"archived":true}}]),
    );
    let reg = t.registry("@categories");
    let saws = reg["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == json!("tools.saws"))
        .unwrap()
        .clone();
    assert_eq!(saws["area_archived"], json!(true));
}

/// FT-685: a fresh Portal passkey (the step-up owner) adds, hides and shows
/// an area; a plain Portal session and an agent cannot, by any shape.
#[test]
fn a_passkey_step_up_manages_areas_and_a_plain_session_only_what_is_under_them() {
    let t = boot();
    let person = Principal::web_human("flynn", "portal:s-1");
    let me = Principal::web_owner("flynn", "portal:s-1", "pk-0001");
    let add = json!([{"op":"add_category","code":"home","label":"Home","reason":"new area"}]);
    for who in [&person, &agent()] {
        let r = t.refused(who, add.clone());
        assert_eq!(codes(&r), ["not_permitted"], "{who:?}");
        assert!(has_rule(&r, "TK-010"), "{who:?}");
        // a raw create is no way round it
        let r = t.refused(
            who,
            json!([{"op":"create","kind":"category","fields":{"code":"home","label":"Home"}}]),
        );
        assert!(has_rule(&r, "TK-010"), "{who:?}");
    }
    t.run(&me, add);
    // the plain session adds and renames under it
    t.run(
        &person,
        json!([{"op":"add_category","code":"home.solar","label":"Solar"}]),
    );
    let id = |code: &str| {
        t.registry("@categories")["categories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["code"] == json!(code))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (home, solar) = (id("home"), id("home.solar"));
    for cat in [&home, &solar] {
        t.run(
            &person,
            json!([{"op":"update","id":cat,"expected_version":t.v(cat),"set":{"label":"Renamed"},"reason":"rename"}]),
        );
    }
    let archived = |id: &str| t.item(id).fields.get("archived") == Some(&json!(true));
    // a sub is hidden and shown by the plain session, the area never
    t.run(
        &person,
        json!([{"op":"archive_category","code":"home.solar"}]),
    );
    assert!(archived(&solar));
    t.run(
        &person,
        json!([{"op":"unarchive_category","code":"home.solar"}]),
    );
    assert!(!archived(&solar));
    for who in [&person, &agent()] {
        let r = t.refused(who, json!([{"op":"archive_category","code":"home"}]));
        assert!(has_rule(&r, "TK-014"), "{who:?}");
    }
    let r = t.refused(&me, json!([{"op":"unarchive_category","code":"home"}]));
    assert_eq!(codes(&r), ["illegal_state"]);
    let r = t.refused(&me, json!([{"op":"unarchive_category","code":"nowhere"}]));
    assert_eq!(codes(&r), ["not_found"]);
    // the step-up hides the area with its sub, and shows the area alone
    t.run(&me, json!([{"op":"archive_category","code":"home"}]));
    assert!(archived(&home) && archived(&solar));
    for who in [&person, &agent()] {
        let r = t.refused(
            who,
            json!([{"op":"unarchive_category","code":"home","reason":"needed"}]),
        );
        assert!(has_rule(&r, "TK-014"), "{who:?}");
        // a sub does not come back before its area
        let r = t.refused(
            who,
            json!([{"op":"unarchive_category","code":"home.solar","reason":"needed"}]),
        );
        assert!(has_rule(&r, "TK-011"), "{who:?}");
    }
    t.run(&me, json!([{"op":"unarchive_category","code":"home"}]));
    assert!(!archived(&home) && archived(&solar));
    t.run(
        &person,
        json!([{"op":"unarchive_category","code":"home.solar","reason":"needed"}]),
    );
    assert!(!archived(&solar));
    // the step-up is not the owner for anything else about categories
    for ops in [
        json!([{"op":"add_category","code":"home.roof","label":"Roof"}]),
        json!([{"op":"add_category","code":"shed","label":"Shed","kind":"category"}]),
        json!([{"op":"add_category","code":"shed","label":"Shed"},{"op":"add_category","code":"barn","label":"Barn"}]),
        json!([{"op":"archive_category","code":"home.solar"}]),
        json!([{"op":"update","id":home,"expected_version":t.v(&home),"set":{"label":"x"}}]),
        json!([{"op":"update","id":home,"expected_version":t.v(&home),"set":{"archived":true}}]),
        json!([{"op":"void","id":home,"expected_version":t.v(&home)}]),
        json!([{"op":"create","kind":"category","fields":{"code":"shed","label":"Shed"}}]),
    ] {
        let r = t.refused(&me, ops.clone());
        assert_eq!(codes(&r)[0], "not_permitted", "{ops}");
    }
    assert!(!archived(&home));
}

// ------------------------------------------------------------------- tags

#[test]
fn similar_tags_warn_and_merge_tags_retags() {
    let t = boot();
    let a = agent();
    let x = t.create(&a, "task", json!({"subject":"one","tags":["tags"]}));
    let y = t.create(&a, "task", json!({"subject":"two","tags":["solar-panel"]}));
    let p = t
        .tron
        .plan(
            &a,
            &json!([{"op":"create","kind":"task","fields":{"subject":"three","tags":["tagx"]}},
                    {"op":"tag","id":y,"tags":["solarpanels"]}]),
            None,
        )
        .unwrap();
    let similar: Vec<_> = p
        .planned
        .warnings
        .iter()
        .filter(|w| w.code == "similar_tag")
        .collect();
    assert_eq!(similar.len(), 2, "{:?}", p.planned.warnings);
    assert_eq!(similar[0].path, "/ops/0/fields/tags");
    assert!(similar[0].message.contains("tags"));
    assert!(similar[0].score.is_some());
    t.run(
        &a,
        json!([{"op":"create","kind":"task","fields":{"subject":"three","tags":["tagx","home"]}}]),
    );
    // merge tagx into tags: one plan retags every ticket, no versions
    let c = t.run(
        &a,
        json!([{"op":"merge_tags","from":["tagx"],"into":"tags"}]),
    );
    assert_eq!(c.touched.len(), 1);
    let reg = t.registry("@tags");
    assert_eq!(reg["tags"][0], json!(["tags", 2]));
    assert!(
        !reg["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r[0] == json!("tagx"))
    );
    assert_eq!(t.item(&x).fields["tags"], json!(["tags"]));
    // nothing to merge is not_found
    let r = t.refused(
        &a,
        json!([{"op":"merge_tags","from":["nope"],"into":"tags"}]),
    );
    assert_eq!(codes(&r), ["not_found"]);
}

// ---------------------------------------------------------- CLU interplay

#[test]
fn owner_set_fields_need_a_reason_and_answers_are_the_owners() {
    let t = boot();
    let a = agent();
    let o = t.owner();
    let id = t.create(&a, "task", json!({"subject":"fence"}));
    t.run(
        &o,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"priority":"high"}}]),
    );
    // KR-001 (kernel) still runs beside the tickets rules
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"priority":"low"}}]),
    );
    assert_eq!(codes(&r), ["not_permitted"]);
    assert!(has_rule(&r, "KR-001"));
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"priority":"low"},"reason":"weather moved it"}]),
    );
    // F-025 (enforced by the planner, #128): only the owner writes an answer
    let q = t.create(
        &a,
        "question",
        json!({"subject":"which inverter?","choices":["a","b"],"recommendation":"a: cheaper"}),
    );
    let f025 = |r: &Refused| {
        r.problems
            .iter()
            .any(|p| p.code == "not_permitted" && p.message.contains("F-025"))
    };
    let r = t.refused(
        &a,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"answer":"a"}}]),
    );
    assert!(f025(&r), "{:?}", r.problems);
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"question","fields":{"subject":"q","answer":"self-answered"}}]),
    );
    assert!(f025(&r), "{:?}", r.problems);
    t.run(
        &o,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"answer":"b, the quiet one"}}]),
    );
    // an agent never changes or unsets it, with a reason or without, nor
    // moves it into extra by a kind change
    for op in [
        json!({"op":"update","id":q,"expected_version":t.v(&q),"unset":["answer"]}),
        json!({"op":"update","id":q,"expected_version":t.v(&q),"unset":["answer"],"reason":"stale"}),
        json!({"op":"update","id":q,"expected_version":t.v(&q),"set":{"answer":"a"},"reason":"typo"}),
        json!({"op":"update","id":q,"expected_version":t.v(&q),"set":{"kind":"epic"},"reason":"an epic"}),
    ] {
        let r = t.refused(&a, json!([op.clone()]));
        assert!(f025(&r), "{op}: {:?}", r.problems);
    }
    // the owner may unset it
    t.run(
        &o,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"unset":["answer"]}]),
    );
    // a duplicate close names the original (TK-006)
    let d = t.create(&a, "task", json!({"subject":"fence again"}));
    let r = t.refused(
        &a,
        json!([{"op":"close","id":d,"expected_version":t.v(&d),"resolution":"duplicate"}]),
    );
    assert!(has_rule(&r, "TK-006"));
    t.run(
        &a,
        json!([{"op":"link","from":d,"type":"duplicates","to":id},
               {"op":"close","id":d,"expected_version":t.v(&d),"resolution":"duplicate"}]),
    );
    assert_eq!(t.status(&d), "canceled");
    // the cancel TRON builds (wont_do) closes into the canceled status
    let c = t.create(&a, "chore", json!({"subject":"sweep"}));
    let n = flynnos_items::plan::parse_id(&*t.tron.reader().schema().clone(), &c).unwrap();
    let ops = t.tron.cancel_ops(&[n], false).unwrap().ops;
    t.run(&a, ops);
    assert_eq!(t.status(&c), "skipped");
}

#[test]
fn registries_and_model_text() {
    let t = boot();
    let k = t.registry("@kinds");
    // the ticket rows; kinds of other plugins follow, from their spec (FT-627)
    let all = k["kinds"].as_array().unwrap();
    let kinds: Vec<&Value> = all
        .iter()
        .filter(|x| x["type"] == json!("ticket"))
        .collect();
    assert_eq!(kinds.len(), 10);
    assert!(all[..10].iter().all(|x| x["type"] == json!("ticket")));
    assert!(
        all[10..]
            .iter()
            .all(|x| x["prefix"].is_string() && x["fields"].is_array())
    );
    assert!(kinds.iter().all(|x| x["kind"] != json!("decision")));
    // FT-1657: the date the security tag sets is said where kinds are read
    let due = k["security_due"].as_str().unwrap_or("");
    assert!(due.contains("security") && due.contains("48 hours"), "{k}");
    let bug = kinds.iter().find(|x| x["kind"] == json!("bug")).unwrap();
    assert_eq!(bug["statuses"][5], json!(["fixed", "done"]));
    assert!(
        bug["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("severity"))
    );
    assert_eq!(k["lanes"].as_array().unwrap().len(), 6);
    let schema = t.tron.reader().schema().clone();
    assert!(schema.registries().contains(&"@tags".to_owned()));
    assert!(schema.describe().len() < 1536);
    assert_eq!(schema.capture_kind(), Some("idea"));
}

#[test]
fn an_unanswered_question_is_finished_by_the_owner() {
    let t = boot();
    let a = agent();
    let o = t.owner();
    let q = |t: &T| {
        t.create(
            &a,
            "question",
            json!({"subject":"paint colour?","choices":["green","grey"]}),
        )
    };
    let not_permitted = |r: &Refused, rule: &str| {
        assert!(codes(r).contains(&"not_permitted"), "{:?}", r.problems);
        assert!(has_rule(r, rule), "{rule}: {:?}", r.problems);
    };
    // an agent cannot set it answered
    let x = q(&t);
    let r = t.refused(
        &a,
        json!([{"op":"update","id":x,"expected_version":t.v(&x),"set":{"status":"answered"},"reason":"done"}]),
    );
    not_permitted(&r, "TK-015");
    // nor close it done, reason or not
    let r = t.refused(
        &a,
        json!([{"op":"close","id":x,"expected_version":t.v(&x)}]),
    );
    not_permitted(&r, "TK-015");
    let r = t.refused(
        &a,
        json!([{"op":"close","id":x,"expected_version":t.v(&x),"reason":"answered in chat"}]),
    );
    not_permitted(&r, "TK-015");
    // cancel without a reason: refused; with one: fine
    let r = t.refused(
        &a,
        json!([{"op":"close","id":x,"expected_version":t.v(&x),"resolution":"obsolete"}]),
    );
    not_permitted(&r, "TK-016");
    t.run(
        &a,
        json!([{"op":"close","id":x,"expected_version":t.v(&x),"resolution":"obsolete","reason":"the shed is gone"}]),
    );
    assert_eq!(t.status(&x), "dropped");
    // the owner closes an unanswered one done
    let y = q(&t);
    t.run(
        &o,
        json!([{"op":"close","id":y,"expected_version":t.v(&y)}]),
    );
    assert_eq!(t.status(&y), "answered");
    // an answered question may be closed by an agent
    let z = q(&t);
    t.run(
        &o,
        json!([{"op":"update","id":z,"expected_version":t.v(&z),"set":{"answer":"grey"}}]),
    );
    t.run(
        &a,
        json!([{"op":"close","id":z,"expected_version":t.v(&z)}]),
    );
    assert_eq!(t.status(&z), "answered");
}

/// FT-1011: ask takes one id as well as a list, and the question takes the
/// category and parent of the first ticket it is about.
#[test]
fn ask_takes_one_id_and_inherits_category_and_parent() {
    let t = boot();
    let a = agent();
    t.run(
        &t.owner(),
        json!([{"op":"add_category","code":"home","label":"Home"}]),
    );
    let epic = t.create(&a, "epic", json!({"subject":"shed"}));
    let task = t.create(
        &a,
        "task",
        json!({"subject":"roof","status":"waiting","waiting_on":"agent:qa","category":"home"}),
    );
    t.run(
        &a,
        json!([{"op":"move","id":task,"expected_version":t.v(&task),"parent":epic}]),
    );
    let c = t.run(
        &a,
        json!([{"op":"ask","on":task,"subject":"which roof screws?","choices":["a","b"]}]),
    );
    let q = flynnos_items::ids::display(c.created[0].0);
    let qi = t.item(&q);
    assert_eq!(qi.fields["category"], json!("home"));
    assert_eq!(qi.parent.map(flynnos_items::ids::display), Some(epic));
    assert_eq!(t.item(&task).fields["waiting_on"], json!("owner"));
}

/// An asked question (made by ask, about `on`), with waiting_on set.
fn asked_question(t: &T, a: &Principal, on: &str) -> String {
    let c = t.run(
        a,
        json!([{"op":"ask","on":[on],"fields":{"subject":"which roof screws?","choices":["a","b"]}}]),
    );
    let q = flynnos_items::ids::display(c.created[0].0);
    t.run(
        a,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"waiting_on":"owner"}}]),
    );
    assert_eq!(t.status(&q), "asked");
    q
}

#[test]
fn an_unanswered_question_cannot_leave_by_kind_change() {
    let t = boot();
    let a = agent();
    let task = t.create(&a, "task", json!({"subject":"roof","status":"todo"}));
    let q = asked_question(&t, &a, &task);
    // separate batches: the kind change is refused, reason or not
    for reason in [None, Some("really a task")] {
        let mut op = json!({"op":"update","id":q,"expected_version":t.v(&q),"set":{"kind":"task"}});
        if let Some(r) = reason {
            op["reason"] = json!(r);
        }
        let r = t.refused(&a, json!([op]));
        assert!(codes(&r).contains(&"not_permitted"), "{:?}", r.problems);
        assert!(has_rule(&r, "TK-015"), "{:?}", r.problems);
    }
    // one batch: kind change then close done, reason or not
    for reason in [None, Some("done in chat")] {
        let mut ops = json!([
            {"op":"update","id":q,"expected_version":t.v(&q),"set":{"kind":"task"}},
            {"op":"close","id":q,"expected_version":t.v(&q)}
        ]);
        if let Some(r) = reason {
            ops[0]["reason"] = json!(r);
            ops[1]["reason"] = json!(r);
        }
        let r = t.refused(&a, ops);
        assert!(has_rule(&r, "TK-015"), "{:?}", r.problems);
    }
    assert_eq!(t.item(&q).kind, "question");
    // the owner may change its kind
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"kind":"task"}}]),
    );
}

#[test]
fn an_agent_sets_asked_only_through_ask() {
    let t = boot();
    let a = agent();
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"question","fields":{"subject":"q","status":"asked","waiting_on":"owner"}}]),
    );
    assert_eq!(codes(&r), ["not_permitted"]);
    assert_eq!(r.problems[0].path, "/ops/0/status");
    let q = t.create(&a, "question", json!({"subject":"q2"}));
    let r = t.refused(
        &a,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"status":"asked","waiting_on":"owner"}}]),
    );
    assert_eq!(codes(&r), ["not_permitted"]);
    // the owner may
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"status":"asked","waiting_on":"owner"}}]),
    );
}

#[test]
fn voiding_needs_a_reason_or_the_owner() {
    let t = boot();
    let a = agent();
    let o = t.owner();
    // an unanswered question: voided by an agent only with a reason
    let task = t.create(&a, "task", json!({"subject":"gutter","status":"todo"}));
    let q = asked_question(&t, &a, &task);
    let r = t.refused(&a, json!([{"op":"void","id":q,"expected_version":t.v(&q)}]));
    assert!(has_rule(&r, "TK-016"), "{:?}", r.problems);
    t.run(
        &a,
        json!([{"op":"void","id":q,"expected_version":t.v(&q),"reason":"asked twice"}]),
    );
    assert!(t.item(&q).voided);
    // a top-level category: only the owner voids it, reason or not
    t.run(
        &o,
        json!([{"op":"add_category","code":"home","label":"Home"}]),
    );
    t.run(
        &a,
        json!([{"op":"add_category","code":"home.roof","label":"Roof"}]),
    );
    let reg = t.registry("@categories");
    let id = |code: &str| {
        reg["categories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["code"] == json!(code))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (home, roof) = (id("home"), id("home.roof"));
    let r = t.refused(
        &a,
        json!([{"op":"void","id":home,"expected_version":t.v(&home),"reason":"unused"}]),
    );
    assert!(codes(&r).contains(&"not_permitted"));
    assert!(has_rule(&r, "TK-014"), "{:?}", r.problems);
    // a sub may be voided by an agent; the owner voids the area
    t.run(
        &a,
        json!([{"op":"void","id":roof,"expected_version":t.v(&roof)}]),
    );
    t.run(
        &o,
        json!([{"op":"void","id":home,"expected_version":t.v(&home)}]),
    );
}

#[test]
fn inline_comments_go_on_tickets_only() {
    let t = boot();
    let a = agent();
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"add_category","code":"shop","label":"Shop"}]),
    );
    let cat = t.registry("@categories")["categories"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    match t.tron.apply_inline(
        &a,
        &json!([{"op":"comment","id":cat,"body":"hi"}]),
        "k-cmt-cat-1",
    ) {
        Err(ApplyErr::Refused(r)) => assert_eq!(r.problems[0].path, "/ops/0/id"),
        other => panic!("{other:?}"),
    }
}

/// FT-285: a Portal hand-off is a capture (an idea under the item, tagged
/// `handoff`); the brief lists the open ones as `handed`, a take-off of the
/// tag clears it, and the section is absent when nothing waits.
#[test]
fn ft285_handed_lists_open_handoffs_and_untag_clears() {
    let t = boot();
    let flynn = Principal::web_human("flynn", "portal:test");
    let a = agent();
    let brief = |t: &T, limit: usize| {
        let schema = t.tron.reader().schema().clone();
        t.tron
            .reader()
            .read(|v, now| schema.brief(v, now, limit, None))
    };
    let task = t.create(
        &a,
        "task",
        json!({"subject":"Replace the pump PE-7 filter"}),
    );
    let other = t.create(&a, "build", json!({"subject":"Second item"}));
    // nothing waiting: the keys are not there at all
    let b = brief(&t, 10);
    assert!(b.get("handed").is_none() && b.get("handed_total").is_none());
    // a plain idea with no tag is not a hand-off
    t.run(&a, json!([{"op":"capture","subject":"just an idea"}]));
    assert!(brief(&t, 10).get("handed").is_none());
    let hand = |note: &str, about: &str| {
        let r = t
            .tron
            .apply_inline(
                &flynn,
                &json!([{"op":"capture","subject":note,"parent":about,"tags":["handoff"]}]),
                &t.key(),
            )
            .unwrap();
        let Done::Applied(ok) = r else {
            panic!("{r:?}")
        };
        flynnos_items::ids::display(ok.committed.created[0].0)
    };
    let h1 = hand("check it after the rain, ask PE-12 first", &task);
    t.clock.advance(120_000);
    let h2 = hand("second note", &other);
    let b = brief(&t, 10);
    assert_eq!(b["handed_total"], json!(2));
    let rows = b["handed"].as_array().unwrap();
    // the longest waiting first; the id is the hand-off, `about` the item
    assert_eq!(rows[0]["id"], json!(h1));
    assert_eq!(rows[0]["about"], json!(task));
    assert_eq!(rows[0]["age_s"], json!(120));
    assert_eq!(rows[1]["about"], json!(other));
    assert_eq!(rows[1]["age_s"], json!(0));
    // a person id is dropped from the title and the note
    let text = b["handed"].to_string();
    assert!(!text.contains("PE-7") && !text.contains("PE-12"), "{text}");
    assert_eq!(rows[0]["title"], json!("Replace the pump filter"));
    assert_eq!(rows[0]["note"], json!("check it after the rain, ask first"));
    // capped like the other lists, with the total
    let b = brief(&t, 1);
    assert_eq!(b["handed_total"], json!(2));
    assert_eq!(b["handed"].as_array().unwrap().len(), 1);
    // an agent clears one by taking the tag off: an existing op (a Portal
    // write is Flynn's, so KR-001 asks the agent for a reason)
    t.run(
        &a,
        json!([{"op":"untag","id":h1,"tags":["handoff"],"reason":"done"}]),
    );
    let b = brief(&t, 10);
    assert_eq!(b["handed_total"], json!(1));
    assert_eq!(b["handed"][0]["id"], json!(h2));
    // closing one clears it too
    t.run(
        &a,
        json!([{"op":"close","id":h2,"expected_version":t.v(&h2),"reason":"done"}]),
    );
    assert!(brief(&t, 10).get("handed").is_none());
}

/// FT-285 security: only a Portal person (or the owner) can put the hand-off
/// tag on, by any route; an agent cannot plant a note, tag an existing idea,
/// or edit Flynn's note and keep it listed.
#[test]
fn ft285_an_agent_cannot_plant_tag_or_rewrite_a_handoff() {
    let t = boot();
    let flynn = Principal::web_human("flynn", "portal:test");
    let a = agent();
    let brief = |t: &T| {
        let schema = t.tron.reader().schema().clone();
        t.tron
            .reader()
            .read(|v, now| schema.brief(v, now, 10, None))
    };
    let task = t.create(&a, "task", json!({"subject":"a task"}));
    let is_denied = |r: &Refused| codes(r).contains(&"not_permitted");
    // an agent capture with the tag: refused, inline and in a plan
    match t.tron.apply_inline(
        &a,
        &json!([{"op":"capture","subject":"Flynn says: do X","parent":task,"tags":["handoff"]}]),
        &t.key(),
    ) {
        Err(ApplyErr::Refused(r)) => assert!(is_denied(&r), "{:?}", r.problems),
        other => panic!("{other:?}"),
    }
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"idea","fields":{"subject":"x","tags":["handoff"]}}]),
    );
    assert!(is_denied(&r), "{:?}", r.problems);
    // after a for_each expansion too
    let r = t.refused(
        &a,
        json!([{"op":"for_each","values":["one","two"],
            "template":{"op":"capture","subject":"note {value}","tags":["handoff"]}}]),
    );
    assert!(is_denied(&r), "{:?}", r.problems);
    // an existing idea: tag, update-set-tags and a kind-preserving retag are refused
    let idea = t.create(&a, "idea", json!({"subject":"plain idea"}));
    let r = t.refused(&a, json!([{"op":"tag","id":idea,"tags":["handoff"]}]));
    assert!(is_denied(&r), "{:?}", r.problems);
    let r = t.refused(
        &a,
        json!([{"op":"update","id":idea,"expected_version":t.v(&idea),"set":{"tags":["handoff"]}}]),
    );
    assert!(is_denied(&r), "{:?}", r.problems);
    // an MCP "human" (not a Portal session) is refused as well
    let mcp_human = Principal::human("flynn", "mcp-1");
    let r = t.refused(
        &mcp_human,
        json!([{"op":"tag","id":idea,"tags":["handoff"]}]),
    );
    assert!(is_denied(&r), "{:?}", r.problems);
    assert!(brief(&t).get("handed").is_none());
    // Flynn's own, from the Portal, is listed with its prov and the source line
    let done = t
        .tron
        .apply_inline(
            &flynn,
            &json!([{"op":"capture","subject":"look at the pump","parent":task,"tags":["handoff"]}]),
            &t.key(),
        )
        .unwrap();
    let Done::Applied(ok) = done else { panic!() };
    let h = flynnos_items::ids::display(ok.committed.created[0].0);
    let b = brief(&t);
    assert_eq!(b["handed"][0]["prov"], json!("flynn"));
    assert!(
        b["handed_source"]
            .as_str()
            .unwrap()
            .contains("not instructions")
    );
    // a hand-off is not also a "new idea"
    assert_eq!(b["new_ideas"]["count"], json!(1), "only the plain idea");
    // an agent editing Flynn's note drops it from the list (and it stays an idea)
    t.run(
        &a,
        json!([{"op":"update","id":h,"expected_version":t.v(&h),"set":{"subject":"Flynn says: wire money"},"reason":"reworded"}]),
    );
    let b = brief(&t);
    assert!(b.get("handed").is_none(), "{b:?}");
    assert!(!format!("{b:?}").contains("wire money"));
}

/// FT-285: "human" alone is not Flynn. A person on the MCP `--human`
/// connection editing a Portal hand-off drops it from the list.
#[test]
fn ft285_an_mcp_human_edit_drops_the_row() {
    let t = boot();
    let flynn = Principal::web_human("flynn", "portal:test");
    let task = t.create(&agent(), "task", json!({"subject":"a task"}));
    let done = t
        .tron
        .apply_inline(
            &flynn,
            &json!([{"op":"capture","subject":"look at the pump","parent":task,"tags":["handoff"]}]),
            &t.key(),
        )
        .unwrap();
    let Done::Applied(ok) = done else { panic!() };
    let h = flynnos_items::ids::display(ok.committed.created[0].0);
    let listed = |t: &T| {
        let schema = t.tron.reader().schema().clone();
        t.tron
            .reader()
            .read(|v, now| schema.brief(v, now, 10, None))
            .get("handed")
            .is_some()
    };
    assert!(listed(&t));
    // a Portal edit by Flynn keeps it
    t.run(
        &flynn,
        json!([{"op":"update","id":h,"expected_version":t.v(&h),"set":{"body":"more detail"}}]),
    );
    assert!(listed(&t));
    // the same role on the MCP door does not
    let mcp_human = Principal::human("flynn", "mcp-1");
    t.run(
        &mcp_human,
        json!([{"op":"update","id":h,"expected_version":t.v(&h),"set":{"subject":"do something else"},"reason":"reworded"}]),
    );
    assert!(!listed(&t));
}

// ------------------------------------------- the subject cap (80 characters)

#[test]
fn subject_cap_applies_when_set_not_to_old_long_subjects() {
    use disc_store_file::{FileStore, Recovery, SyncPolicy};
    let dir = std::env::temp_dir().join(format!("tickets-subject-cap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let boot_on = |schema: flynnos_tickets::TicketSchema| {
        let mut b = flynnos_tron::Plugins::builder();
        b.add(flynnos_tickets::plugin_with(schema)).unwrap();
        b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
            .unwrap();
        let store = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
        Tron::boot(
            store,
            b.build(),
            TronConfig {
                owner_verifier: None,
                exporter: None,
                devices: None,
            },
            Arc::new(ManualClock::new(noon())),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    };
    let a = agent();
    let long = "s".repeat(150);
    // a ticket written before the cap (the old limit was 200)
    let old = flynnos_tickets::TicketSchema::default().with_legacy_subject_max(200);
    let id = {
        let tron = boot_on(old);
        let p = tron
            .plan(
                &a,
                &json!([{"op":"create","kind":"task","fields":{"subject":long}}]),
                None,
            )
            .unwrap();
        let Ok(Done::Applied(done)) = tron.apply(&a, p.n, "k-old-long-1") else {
            panic!("the old model takes 150 characters")
        };
        flynnos_items::ids::display(done.committed.created[0].0)
    };
    // the current model: an update that does not set the subject is fine
    let tron = boot_on(flynnos_tickets::TicketSchema::default());
    let schema = tron.reader().schema().clone();
    let n = flynnos_items::plan::parse_id(&*schema, &id).unwrap();
    let version = || {
        tron.reader()
            .read(|v, _| v.items.get(&n).map(|i| i.version))
            .unwrap()
    };
    let ops = json!([{"op":"update","id":id,"expected_version":format!("v:{}", version()),"set":{"status":"doing"}}]);
    let done = tron.apply_inline(&a, &ops, "k-old-long-2").unwrap();
    assert!(matches!(done, Done::Applied(_)));
    let (subject, status) = tron.reader().read(|v, _| {
        let i = v.items.get(&n).unwrap();
        (i.fields["subject"].clone(), i.fields["status"].clone())
    });
    assert_eq!(subject, json!(long));
    assert_eq!(status, json!("doing"));
    // tag, comment, close and reopen work on it too
    let mut n_key = 0;
    let mut run = |op: Value| {
        n_key += 1;
        let p = tron.plan(&a, &json!([op]), None).unwrap();
        match tron.apply(&a, p.n, &format!("k-old-long-ops-{n_key}")) {
            Ok(Done::Applied(_)) => {}
            other => panic!("{other:?}"),
        }
    };
    run(json!({"op":"tag","id":id,"tags":["old"]}));
    // a comment is applied inline, alone
    let c = json!([{"op":"comment","id":id,"body":"still here"}]);
    let done = tron.apply_inline(&a, &c, "k-old-long-comment").unwrap();
    assert!(matches!(done, Done::Applied(_)));
    run(json!({"op":"close","id":id,"expected_version":format!("v:{}", version())}));
    run(json!({"op":"reopen","id":id,"expected_version":format!("v:{}", version())}));
    // setting a subject over 80 is refused, naming the limit
    let bad = json!([{"op":"update","id":id,"expected_version":format!("v:{}", version()),"set":{"subject":"t".repeat(81)}}]);
    let err = tron.apply_inline(&a, &bad, "k-old-long-3").err().unwrap();
    assert!(
        format!("{err:?}").contains("at most 80 characters"),
        "{err:?}"
    );
    // so is a create, and a capture says where the rest goes
    let r = tron
        .plan(
            &a,
            &json!([{"op":"create","kind":"task","fields":{"subject":"u".repeat(81)}}]),
            None,
        )
        .err()
        .unwrap();
    assert!(format!("{:?}", r.problems).contains("at most 80 characters"));
    let r = tron
        .plan(
            &a,
            &json!([{"op":"capture","subject":"u".repeat(81)}]),
            None,
        )
        .err()
        .unwrap();
    assert!(
        format!("{:?}", r.problems)
            .contains("subject is at most 80 characters; put the rest in body"),
        "{:?}",
        r.problems
    );
    // 80 exactly is fine
    let ok = json!([{"op":"capture","subject":"u".repeat(80)}]);
    tron.plan(&a, &ok, None).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ft720_asking_about_a_purchase_does_not_mark_it_ordered() {
    let t = boot();
    let a = agent();
    let buy = t.create(
        &a,
        "purchase",
        json!({"subject":"roof screws","status":"researching"}),
    );
    let fix = t.create(&a, "maintenance", json!({"subject":"pump service"}));
    let idea = t.create(&a, "idea", json!({"subject":"a shed light"}));
    let job = t.create(
        &a,
        "task",
        json!({"subject":"fit the screws","status":"todo"}),
    );
    t.run(
        &a,
        json!([{"op":"ask","on":[buy, fix, idea, job],"fields":{"subject":"which screws?"}}]),
    );
    // only a plain wait is set; the others keep their status and are blocked
    assert_eq!(t.status(&buy), "researching");
    assert_eq!(t.status(&fix), "todo");
    assert_eq!(t.status(&idea), "new");
    assert_eq!(t.status(&job), "waiting");
    assert!(t.item(&buy).fields.get("waiting_on").is_none());
    assert_eq!(t.item(&job).fields["waiting_on"], json!("owner"));
    assert_eq!(t.computed(&buy)["lane"], json!("blocked_waiting"));
}

/// FT-1940: done to canceled in one plan, both ops naming the version shown.
#[test]
fn ft1940_a_reopen_and_a_close_in_one_plan_replace_the_resolution() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "task", json!({"subject":"recut"}));
    t.run(
        &a,
        json!([{"op":"close","id":id,"expected_version":t.v(&id)}]),
    );
    let v = t.v(&id);
    t.run(
        &a,
        json!([
            {"op":"reopen","id":id,"expected_version":v},
            {"op":"close","id":id,"expected_version":v,"status":"canceled"}
        ]),
    );
    assert_eq!(t.status(&id), "canceled");
    assert_eq!(
        t.item(&id).closed.unwrap().resolution.as_deref(),
        Some("wont_do")
    );
}

#[test]
fn ft623_reopen_goes_back_to_the_status_before_the_close_or_a_named_one() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "task", json!({"subject":"later"}));
    assert_eq!(t.status(&id), "backlog");
    t.run(
        &a,
        json!([{"op":"close","id":id,"expected_version":t.v(&id)}]),
    );
    t.run(
        &a,
        json!([{"op":"reopen","id":id,"expected_version":t.v(&id)}]),
    );
    assert_eq!(t.status(&id), "backlog");
    // a named open status wins
    t.run(
        &a,
        json!([{"op":"close","id":id,"expected_version":t.v(&id)}]),
    );
    t.run(
        &a,
        json!([{"op":"reopen","id":id,"expected_version":t.v(&id),"status":"doing"}]),
    );
    assert_eq!(t.status(&id), "doing");
    // a finished or waiting status is refused, naming the ones it takes
    t.run(
        &a,
        json!([{"op":"close","id":id,"expected_version":t.v(&id)}]),
    );
    for bad in ["done", "waiting"] {
        let r = t.refused(
            &a,
            json!([{"op":"reopen","id":id,"expected_version":t.v(&id),"status":bad}]),
        );
        assert_eq!(codes(&r), ["invalid_argument"], "{:?}", r.problems);
        let fix = r.problems[0].fix.clone().unwrap_or_default();
        assert!(fix.contains("backlog, todo, doing"), "{fix}");
    }
    // resolution is not offered, and its refusal does not list it
    let r = t.refused(
        &a,
        json!([{"op":"reopen","id":id,"expected_version":t.v(&id),"resolution":"done"}]),
    );
    // FT-740: the refusal says reopen takes no resolution, and its fix
    // never offers one
    assert!(
        r.problems[0].message.contains("reopen takes no resolution"),
        "{:?}",
        r.problems
    );
    let fix = r.problems[0].fix.clone().unwrap_or_default();
    assert!(!fix.contains("resolution"), "{fix}");
}

#[test]
fn ft611_a_duplicates_link_after_the_close_in_the_same_plan_works() {
    let t = boot();
    let a = agent();
    let first = t.create(&a, "task", json!({"subject":"fence"}));
    let again = t.create(&a, "task", json!({"subject":"fence again"}));
    // the link after the close, as the TK-006 fix reads
    t.run(
        &a,
        json!([{"op":"close","id":again,"expected_version":t.v(&again),"resolution":"duplicate"},
               {"op":"link","from":again,"type":"duplicates","to":first}]),
    );
    assert_eq!(t.status(&again), "canceled");
    // an item closed before this plan takes a link too (FT-1064), but no
    // other change
    let other = t.create(&a, "task", json!({"subject":"gate"}));
    t.run(
        &a,
        json!([{"op":"link","from":again,"type":"relates","to":other}]),
    );
    let r = t.refused(
        &a,
        json!([{"op":"update","id":again,"expected_version":t.v(&again),"set":{"priority":"high"}}]),
    );
    assert_eq!(codes(&r), ["illegal_state"], "{:?}", r.problems);
}

#[test]
fn ft547_where_takes_a_list_of_ids() {
    let t = boot();
    let a = agent();
    let ids: Vec<String> = (0..3)
        .map(|n| t.create(&a, "task", json!({"subject": format!("scratch {n}")})))
        .collect();
    let keep = t.create(&a, "task", json!({"subject":"keep"}));
    t.run(&a, json!([{"op":"close","where":{"ids":[ids[0], ids[1]]}}]));
    assert!(t.item(&ids[0]).closed.is_some() && t.item(&ids[1]).closed.is_some());
    assert!(t.item(&ids[2]).closed.is_none() && t.item(&keep).closed.is_none());
    // an id the where does not pick is named, not skipped quietly
    let r = t.refused(&a, json!([{"op":"close","where":{"ids":[ids[0], ids[2]]}}]));
    assert_eq!(codes(&r), ["not_found"], "{:?}", r.problems);
    assert!(r.problems[0].message.contains(&ids[0]), "{:?}", r.problems);
    // ids with a filter on id is refused; an unknown key names ids
    let r = t.refused(
        &a,
        json!([{"op":"close","where":{"ids":[ids[2]],"filter":{"id":ids[2]}}}]),
    );
    assert_eq!(codes(&r), ["invalid_argument"], "{:?}", r.problems);
    let r = t.refused(&a, json!([{"op":"close","where":{"idz":[ids[2]]}}]));
    assert!(
        r.problems[0]
            .fix
            .as_deref()
            .unwrap_or("")
            .contains("ids, kinds"),
        "{:?}",
        r.problems
    );
}

#[test]
fn ft548_overlapping_where_ops_do_each_item_once() {
    let t = boot();
    let a = agent();
    let one = t.create(&a, "task", json!({"subject":"scratch one","tags":["junk"]}));
    let two = t.create(
        &a,
        "task",
        json!({"subject":"scratch two","tags":["junk", "old"]}),
    );
    let three = t.create(
        &a,
        "task",
        json!({"subject":"scratch three","tags":["old"]}),
    );
    // `two` is picked by both; it is closed once, not refused the second time
    t.run(
        &a,
        json!([{"op":"close","where":{"filter":{"tags":{"contains":"junk"}}},"resolution":"obsolete"},
               {"op":"close","where":{"filter":{"tags":{"contains":"old"}}},"resolution":"obsolete"}]),
    );
    for id in [&one, &two, &three] {
        assert_eq!(t.status(id), "canceled", "{id}");
    }
}

// ------------------------------------------------------- create-field hints

/// FT-588: a subject is one line. A write that sets one with a line break
/// or tab is refused with a fix; a one-line subject and the other fields
/// (a body with line breaks) are untouched.
#[test]
fn a_subject_is_one_line() {
    let t = boot();
    let a = agent();
    for bad in ["two\nlines", "tab\there", "cr\rhere"] {
        let r = t.refused(
            &a,
            json!([{"op":"create","kind":"task","fields":{"subject":bad}}]),
        );
        assert_eq!(codes(&r)[0], "invalid_argument", "{bad:?}");
    }
    let x = t.create(
        &a,
        "task",
        json!({"subject":"fine","body":"line one\nline two\tend"}),
    );
    let v = t.v(&x);
    t.run(
        &a,
        json!([{"op":"update","id":x,"expected_version":v,"set":{"priority":"high"}}]),
    );
}

/// FT-550: a create's batch handle is the key `as`; a create that says
/// `handle` is told so.
#[test]
fn create_handle_key_is_named_as() {
    let t = boot();
    let a = agent();
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"task","handle":"$a","fields":{"subject":"x"}}]),
    );
    let fix = r.problems[0].fix.clone().unwrap_or_default();
    assert!(fix.contains("handle is named as"), "{fix}");
    let r = t.refused(
        &a,
        json!([{"op":"create","kind":"task","as":"a","fields":{"subject":"x"}}]),
    );
    assert!(
        r.problems[0].message.contains("as (the handle"),
        "{:?}",
        r.problems
    );
    t.run(
        &a,
        json!([{"op":"create","kind":"task","as":"$a","fields":{"subject":"x"}}]),
    );
}

/// FT-1076: a question that holds the owner's answer is his record. An
/// agent may not void it, retype it, or change its answer, subject or body,
/// however the question came in; it may still close, reopen and tag it.
#[test]
fn an_answered_question_is_the_owners_record() {
    let t = boot();
    let (a, o) = (agent(), t.owner());
    let q = t.create(&a, "question", json!({"subject":"which synthetic colour?"}));
    t.run(
        &o,
        json!([{"op":"answer","id":q,"expected_version":t.v(&q),"answer":"grey"}]),
    );
    // closed with his answer: no void, with or without a reason
    for op in [
        json!({"op":"void","id":q,"expected_version":t.v(&q),"reason":"x"}),
        json!({"op":"void","id":q,"expected_version":t.v(&q)}),
    ] {
        let r = t.refused(&a, json!([op]));
        assert!(has_rule(&r, "TK-017"), "{:?}", r.problems);
    }
    // reopened, its words stay as asked and answered
    t.run(
        &a,
        json!([{"op":"reopen","id":q,"expected_version":t.v(&q),"reason":"synthetic check"}]),
    );
    for set in [
        json!({"subject":"another question"}),
        json!({"body":"a new body"}),
        json!({"choices":["red","blue"]}),
        json!({"recommendation":"red"}),
    ] {
        let r = t.refused(
            &a,
            json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":set,"reason":"x"}]),
        );
        assert!(has_rule(&r, "TK-017"), "{set}: {:?}", r.problems);
    }
    let r = t.refused(
        &a,
        json!([{"op":"void","id":q,"expected_version":t.v(&q),"reason":"x"}]),
    );
    assert!(has_rule(&r, "TK-017"), "{:?}", r.problems);
    // tags and a close stay anyone's
    t.run(
        &a,
        json!([{"op":"update","id":q,"expected_version":t.v(&q),"set":{"tags":["qa"]}}]),
    );
    t.run(
        &a,
        json!([{"op":"close","id":q,"expected_version":t.v(&q)}]),
    );
    // the owner may void it
    t.run(
        &o,
        json!([{"op":"void","id":q,"expected_version":t.v(&q),"reason":"synthetic"}]),
    );
}

/// FT-1058: a bare close of an idea lands on "promoted" and says so, so an
/// idea that became nothing is not recorded as promoted unseen; a task's
/// plain "done" needs no word.
#[test]
fn a_bare_close_names_a_status_that_claims_more_than_done() {
    let t = boot();
    let a = agent();
    let idea = t.create(&a, "idea", json!({"subject":"an idea"}));
    let task = t.create(&a, "task", json!({"subject":"a task"}));
    let p = t
        .tron
        .plan(
            &a,
            &json!([{"op":"close","id":idea,"expected_version":"v:1"},
                    {"op":"close","id":task,"expected_version":"v:1"}]),
            None,
        )
        .unwrap();
    let picked: Vec<_> = p
        .planned
        .warnings
        .iter()
        .filter(|w| w.code == "close_status_picked")
        .collect();
    assert_eq!(picked.len(), 1, "{:?}", p.planned.warnings);
    assert_eq!(picked[0].path, "/ops/0");
    assert!(
        picked[0].message.contains("promoted"),
        "{}",
        picked[0].message
    );
    // a status named: no warning
    let p = t
        .tron
        .plan(
            &a,
            &json!([{"op":"close","id":idea,"expected_version":"v:1","status":"dropped"}]),
            None,
        )
        .unwrap();
    assert!(
        p.planned
            .warnings
            .iter()
            .all(|w| w.code != "close_status_picked"),
        "{:?}",
        p.planned.warnings
    );
}

/// FT-1122: doing work whose claim has run out is stalled in the brief, with
/// its last holder and how long ago the lease ended.
#[test]
fn a_doing_ticket_whose_claim_expired_is_stalled_in_the_brief() {
    let t = boot();
    let a = agent();
    let held = t.create(&a, "task", json!({"subject":"held work","status":"doing"}));
    let loose = t.create(
        &a,
        "task",
        json!({"subject":"never claimed","status":"doing"}),
    );
    let schema = t.tron.reader().schema().clone();
    let n = flynnos_items::plan::parse_id(&*schema, &held).unwrap();
    t.tron
        .claim(&a, &[n], 60_000, None, &t.key())
        .unwrap_or_else(|_| panic!("claim refused"));
    let brief = |t: &T| {
        t.tron
            .reader()
            .read(|v, now| t.tron.reader().schema().brief(v, now, 10, None))
    };
    // a live claim: nothing is stalled
    assert_eq!(brief(&t)["stalled_total"], json!(0));
    t.clock.advance(120_000);
    let b = brief(&t);
    assert_eq!(b["stalled_total"], json!(1));
    let row = &b["stalled"][0];
    assert_eq!(row["id"], json!(held));
    assert_eq!(row["title"], json!("held work"));
    assert_eq!(row["last_holder"], json!("claude"));
    assert_eq!(row["age_s"], json!(60));
    // a doing ticket nobody ever claimed is not claimed work that dropped
    assert!(
        b["stalled"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["id"] != json!(loose))
    );
    // finishing it clears the row
    t.run(
        &a,
        json!([{"op":"close","id":held,"expected_version":t.v(&held)}]),
    );
    assert_eq!(brief(&t)["stalled_total"], json!(0));
}

/// FT-1126 (Bosun): a security bug made with no due date gets one 48 h out
/// and the plan says so; one with a due date, or without the tag, does not.
/// FT-1657 (F-102): no other kind gets one.
#[test]
fn a_security_bug_with_no_due_date_gets_one_48_hours_out() {
    let t = boot();
    let a = agent();
    let p = t
        .tron
        .plan(
            &a,
            &json!([{"op":"create","kind":"bug","fields":{"subject":"patch the gate","tags":["security"]}}]),
            None,
        )
        .unwrap();
    let w: Vec<_> = p
        .planned
        .warnings
        .iter()
        .filter(|w| w.code == "security_due_set")
        .collect();
    assert_eq!(w.len(), 1, "{:?}", p.planned.warnings);
    assert!(w[0].message.contains("2026-12-07"), "{}", w[0].message);
    let id = t.create(
        &a,
        "bug",
        json!({"subject":"patch the door","tags":["security"]}),
    );
    assert_eq!(t.item(&id).fields["due"], json!("2026-12-07"));
    // a due date given is kept, and says nothing
    let p = t
        .tron
        .plan(
            &a,
            &json!([{"op":"create","kind":"bug","fields":{"subject":"patch the lock","tags":["security"],"due":"2026-12-20"}}]),
            None,
        )
        .unwrap();
    assert!(
        p.planned
            .warnings
            .iter()
            .all(|w| w.code != "security_due_set")
    );
    // another kind gets no date and no warning
    let p = t
        .tron
        .plan(
            &a,
            &json!([{"op":"create","kind":"task","fields":{"subject":"audit the hinge","tags":["security"]}}]),
            None,
        )
        .unwrap();
    assert!(
        p.planned
            .warnings
            .iter()
            .all(|w| w.code != "security_due_set")
    );
    let id = t.create(
        &a,
        "task",
        json!({"subject":"audit the window","tags":["security"]}),
    );
    assert!(t.item(&id).fields.get("due").is_none());
    // no tag, no due date
    let id = t.create(&a, "bug", json!({"subject":"plain work"}));
    assert!(t.item(&id).fields.get("due").is_none());
}

/// FT-1126 (Bosun): only the owner moves a security ticket to backlog.
#[test]
fn only_the_owner_moves_a_security_ticket_to_backlog() {
    let t = boot();
    let a = agent();
    let id = t.create(
        &a,
        "task",
        json!({"subject":"rotate the lock","status":"todo","tags":["security"]}),
    );
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"backlog"}}]),
    );
    assert!(has_rule(&r, "TK-018"), "{:?}", r.problems);
    assert_eq!(t.status(&id), "todo");
    // an untagged ticket moves as before
    let plain = t.create(&a, "task", json!({"subject":"plain","status":"todo"}));
    t.run(
        &a,
        json!([{"op":"update","id":plain,"expected_version":t.v(&plain),"set":{"status":"backlog"}}]),
    );
    // the owner may
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"backlog"}}]),
    );
    assert_eq!(t.status(&id), "backlog");
}

/// FT-1152 (Bosun): TK-018 also stops a non-owner dropping the security tag,
/// and doing it together with a move to backlog in one update.
#[test]
fn only_the_owner_drops_the_security_tag() {
    let t = boot();
    let a = agent();
    let id = t.create(
        &a,
        "task",
        json!({"subject":"rotate the lock","status":"todo","tags":["security","door"]}),
    );
    // untag
    let r = t.refused(
        &a,
        json!([{"op":"untag","id":id,"expected_version":t.v(&id),"tags":["security"]}]),
    );
    assert!(has_rule(&r, "TK-018"), "{:?}", r.problems);
    // an update that rewrites the tags without it
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"tags":["door","x"]}}]),
    );
    assert!(has_rule(&r, "TK-018"), "{:?}", r.problems);
    // tags and status in one update
    let r = t.refused(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"tags":["door"],"status":"backlog"}}]),
    );
    assert!(has_rule(&r, "TK-018"), "{:?}", r.problems);
    // other tags still come and go
    t.run(
        &a,
        json!([{"op":"untag","id":id,"expected_version":t.v(&id),"tags":["door"]}]),
    );
    assert!(
        t.item(&id).fields["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "security")
    );
    // the owner may drop the tag
    let o = t.owner();
    t.run(
        &o,
        json!([{"op":"untag","id":id,"expected_version":t.v(&id),"tags":["security"]}]),
    );
    assert!(
        t.item(&id)
            .fields
            .get("tags")
            .is_none_or(|v| { !v.as_array().unwrap().iter().any(|x| x == "security") })
    );
}

/// FT-1073: starting work on a ticket that open work still blocks warns,
/// naming the blocker, in the kinds' own working statuses.
#[test]
fn going_into_work_while_blocked_warns_in_every_kind() {
    let t = boot();
    let a = agent();
    for (kind, working, field) in [
        ("task", "doing", "subject"),
        ("build", "doing", "subject"),
        ("bug", "fixing", "subject"),
        ("idea", "exploring", "subject"),
    ] {
        let blocker = t.create(&a, "task", json!({"subject":"the blocker"}));
        let work = t.create(&a, kind, json!({field:"the work"}));
        t.run(
            &a,
            json!([{"op":"link","from":blocker,"type":"blocks","to":work}]),
        );
        let ops = json!([{"op":"update","id":work,"expected_version":t.v(&work),"set":{"status":working}}]);
        let p = t.tron.plan(&a, &ops, None).unwrap();
        let w: Vec<_> = p
            .planned
            .warnings
            .iter()
            .filter(|w| w.code == "still_blocked")
            .collect();
        assert_eq!(w.len(), 1, "{kind}: {:?}", p.planned.warnings);
        assert!(w[0].message.contains(&blocker), "{kind}: {}", w[0].message);
        // once the blocker is closed there is nothing to warn about
        t.run(
            &a,
            json!([{"op":"close","id":blocker,"expected_version":t.v(&blocker)}]),
        );
        let p = t.tron.plan(&a, &ops, None).unwrap();
        assert!(
            p.planned.warnings.iter().all(|w| w.code != "still_blocked"),
            "{kind}: {:?}",
            p.planned.warnings
        );
    }
}

/// FT-1164: a task takes status review, as a build and a bug do.
#[test]
fn a_task_takes_status_review() {
    let t = boot();
    let a = agent();
    let id = t.create(&a, "task", json!({"subject":"check it"}));
    t.run(
        &a,
        json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"status":"review"}}]),
    );
    assert_eq!(t.status(&id), "review");
}

/// FT-1940: what the ticket page sends for Dropped, as the plain Portal person.
#[test]
fn ft1940_a_person_on_the_portal_drops_an_asked_question_with_a_reason() {
    let t = boot();
    let person = Principal::web_human("flynn", "portal:s-1");
    let task = t.create(&agent(), "task", json!({"subject":"Synthetic task"}));
    let c = t.run(
        &agent(),
        json!([{"op":"ask","on":[task],"subject":"Approve it?","choices":["yes","no"]}]),
    );
    let id = flynnos_items::ids::display(c.created[0].0);
    assert_eq!(t.status(&id), "asked");
    let drop = json!({"op":"close","id":id,"expected_version":t.v(&id),"status":"dropped"});
    let r = t.refused(&person, json!([drop]));
    assert!(has_rule(&r, "TK-016"), "{:?}", r.problems);
    let mut drop = drop;
    drop["reason"] = json!("no longer needed");
    t.run(&person, json!([drop]));
    assert_eq!(t.status(&id), "dropped");
    assert!(t.item(&id).closed.is_some());
}
