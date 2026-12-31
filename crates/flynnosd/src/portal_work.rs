//! The Portal's work overview (stage 6): `GET /api/v1/work` over the store.
//!
//! One index over the ledger, not a mirror. Every group comes from the same
//! functions the MCP `brief` uses (`flynnos_mcp::overview`): who holds what
//! (live claims), what waits on the owner, what is blocked and by which open
//! item, what is ready next (urgency order), what is overdue or due soon, and
//! which project each item belongs to (a roadmap step tracks it). Nothing here
//! defines "ready", "blocked" or "urgency" a second time.
//!
//! What is shown is an allowlist, like the item index: an item row is its id,
//! kind, one title field the kind does not mark sensitive, its `status` (same
//! rule), when it last changed and its project. An item whose title is
//! sensitive or unknown, an item of a hidden kind (people, RL-53) and a voided
//! item are left out of every group and every count, and a blocker that is
//! left out is counted (`other_blockers`) but never named. A claim shows who
//! holds it (agent and session), its id (`cl-N`) and when it expires; its
//! token and the token hash are never read.
//!
//! Every number is a real one (RL-16): a group with nothing in it is empty, and
//! `at_ms` is when the answer was read, so the page can show its age.

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use flynnos_items::ids::display;
use flynnos_items::model::View;
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_mcp::overview;
use flynnos_mcp::waiting::on_flynn;
use flynnos_portal_api::WorkSource;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_TITLE: usize = 160;
const MAX_ROWS: usize = 25;
/// Rows asked of the tickets plugin's sections (it reports true totals).
const SECTION_ROWS: usize = 200;

/// The work overview over the item store's read model.
pub struct StoreWork<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreWork<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreWork { reader }
    }
}

/// A plain row for an item, or `None` when the item may not be shown at all
/// (gone, a hidden kind, an unknown kind, or no title that is not sensitive).
fn row(v: &View, schema: &dyn Schema, projects: &Projects, id: u64) -> Option<Value> {
    let it = v.items.get(&id)?;
    if it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()) || schema.hidden_unless(it).is_some() {
        return None;
    }
    let spec = schema.kind(&it.kind)?;
    let title = TITLE_FIELDS.iter().find_map(|f| plain_str(spec, it, f))?;
    Some(json!({
        "id": display(id),
        "kind": it.kind,
        "title": clip(title, MAX_TITLE),
        "status": plain_str(spec, it, "status").map(|s| clip(s, 40)),
        "updated_ms": it.updated.t,
        "project": projects.of(id),
    }))
}

/// Each item's project as `{id, name}`, built once per answer.
struct Projects {
    of: BTreeMap<u64, u64>,
    names: BTreeMap<u64, String>,
}

impl Projects {
    fn new(v: &View, schema: &dyn Schema) -> Projects {
        let names = overview::open_projects(v)
            .filter_map(|p| {
                let spec = schema.kind(&p.kind)?;
                let name = TITLE_FIELDS.iter().find_map(|f| plain_str(spec, p, f))?;
                Some((p.id, clip(name, MAX_TITLE)))
            })
            .collect();
        Projects {
            of: overview::project_of(v),
            names,
        }
    }

    fn of(&self, item: u64) -> Value {
        match self
            .of
            .get(&item)
            .and_then(|p| Some((p, self.names.get(p)?)))
        {
            Some((p, name)) => json!({"id": display(*p), "name": name}),
            None => Value::Null,
        }
    }

    fn id_of(&self, row: &Value) -> Option<String> {
        row.pointer("/project/id")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
}

/// A group: every shown row counted, the first `MAX_ROWS` listed.
struct Group {
    total: usize,
    rows: Vec<Value>,
}

impl Group {
    fn new(rows: Vec<Value>) -> Group {
        Group {
            total: rows.len(),
            rows,
        }
    }

    /// A group of a plugin section: the plugin's own total, less the rows it
    /// sent that may not be shown (so a capped section still counts truthfully).
    fn of_section(s: &overview::Section, rows: Vec<Value>) -> Group {
        let dropped = s.rows.len().saturating_sub(rows.len());
        Group {
            total: s.total.saturating_sub(dropped).max(rows.len()),
            rows,
        }
    }

    fn json(&self) -> Value {
        json!({"total": self.total, "rows": self.rows.iter().take(MAX_ROWS).collect::<Vec<_>>()})
    }

    fn count_by_project(&self, p: &Projects) -> BTreeMap<String, usize> {
        let mut m = BTreeMap::new();
        for r in &self.rows {
            if let Some(id) = p.id_of(r) {
                *m.entry(id).or_default() += 1;
            }
        }
        m
    }
}

fn with(mut r: Value, k: &str, x: Value) -> Value {
    r[k] = x;
    r
}

fn build(v: &View, schema: &dyn Schema, now: i64) -> Value {
    let projects = Projects::new(v, schema);
    let show = |id: u64| row(v, schema, &projects, id);

    // who is working on what
    let mut working = Vec::new();
    let mut working_rows: Vec<Value> = Vec::new();
    for (c, items) in overview::live_claims(v, now) {
        let rows: Vec<Value> = items.iter().filter_map(|i| show(*i)).collect();
        if rows.is_empty() {
            continue;
        }
        working_rows.extend(rows.iter().cloned());
        working.push(json!({
            "claim": format!("cl-{}", c.no),
            "agent": c.holder.agent,
            "session": c.holder.session,
            "expires_ms": c.expires_ms,
            "expires_in_s": (c.expires_ms - now).max(0) / 1000,
            "items": rows,
        }));
    }
    let working_g = Group::new(working_rows);

    // overdue and due soon: the tickets plugin's own sections; waiting on the
    // owner: the one answer of `on_flynn`
    let d = overview::dates(schema, v, now, SECTION_ROWS);
    let rows_of = |s: &overview::Section| -> Vec<Value> {
        s.rows
            .iter()
            .filter_map(|r| {
                let x = show(r.id)?;
                Some(match &r.due {
                    Some(due) => with(x, "due", json!(due)),
                    None => x,
                })
            })
            .collect()
    };
    let on = on_flynn(v, schema, now);
    let asked = overview::Section {
        total: on.len(),
        rows: on
            .iter()
            .take(SECTION_ROWS)
            .map(|&id| overview::SectionRow { id, due: None })
            .collect(),
    };
    let needs = Group::of_section(&asked, rows_of(&asked));
    let overdue = Group::of_section(&d.overdue, rows_of(&d.overdue));
    let due_soon = Group::of_section(&d.due_soon, rows_of(&d.due_soon));

    // blocked, with the open item it waits on
    let blocked: Vec<Value> = overview::blocked(schema, v)
        .into_iter()
        .filter_map(|(id, by)| {
            let r = show(id)?;
            let named: Vec<Value> = by.iter().filter_map(|b| show(*b)).collect();
            let other = by.len() - named.len();
            Some(with(
                with(r, "blocked_by", json!(named)),
                "other_blockers",
                json!(other),
            ))
        })
        .collect();
    let blocked = Group::new(blocked);

    // next: ready tickets first, then the rest (FT-1049), most urgent first in each
    let next: Vec<Value> = overview::next_ready(schema, v, now)
        .into_iter()
        .filter_map(|(id, u, _ready)| {
            let r = show(id)?;
            Some(match u {
                Some(u) => with(r, "urgency", json!(u)),
                None => r,
            })
        })
        .collect();
    let next = Group::new(next);

    // one card per open project, with what is in each group
    let by_group: [(&str, BTreeMap<String, usize>); 6] = [
        ("working", working_g.count_by_project(&projects)),
        ("waiting_on_flynn", needs.count_by_project(&projects)),
        ("blocked", blocked.count_by_project(&projects)),
        ("next", next.count_by_project(&projects)),
        ("overdue", overdue.count_by_project(&projects)),
        ("due_soon", due_soon.count_by_project(&projects)),
    ];
    let project_cards: Vec<Value> = overview::open_projects(v)
        .filter_map(|p| {
            let spec = schema.kind(&p.kind)?;
            let name = projects.names.get(&p.id)?;
            let pid = display(p.id);
            let counts: serde_json::Map<String, Value> = by_group
                .iter()
                .map(|(k, m)| ((*k).to_owned(), json!(m.get(&pid).copied().unwrap_or(0))))
                .collect();
            let progress = if schema.computes(&p.kind, "progress") {
                schema.computed(v, p, now).get("progress").cloned()
            } else {
                None
            };
            Some(json!({
                "id": pid,
                "name": name,
                "status": plain_str(spec, p, "status"),
                "progress": progress.unwrap_or(Value::Null),
                "counts": counts,
            }))
        })
        .take(MAX_ROWS)
        .collect();

    json!({
        "at_ms": now,
        "head": head_of(v),
        "working": working,
        "waiting_on_flynn": needs.json(),
        "blocked": blocked.json(),
        "next": next.json(),
        "overdue": overdue.json(),
        "due_soon": due_soon.json(),
        "projects": project_cards,
    })
}

fn head_of(v: &View) -> u64 {
    if v.any_entry { v.last_seq + 1 } else { 0 }
}

impl<S: disc::Store + Send + Sync + 'static> WorkSource for StoreWork<S>
where
    S::Error: std::fmt::Debug,
{
    fn overview(&self) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, now| build(v, &*schema, now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::TestSchema;
    use flynnos_items::model::{Actor, ItemState};
    use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};
    use flynnos_items::store::{Committed, CounterRng, ManualClock};
    use flynnos_mcp::{Core, Ident};
    use flynnos_platform::HomeZone;
    use flynnos_portal_api::{HomeSource, NowSource};
    use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Plugins, Principal, Tron, TronConfig};
    use std::sync::Arc;

    /// 2026-12-06T12:00Z.
    const NOON: i64 = 1_796_558_400_000;

    struct TestVerifier;
    impl OwnerVerifier for TestVerifier {
        fn verify(&self, session: &str, p: &OwnerProof) -> bool {
            p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
        }
    }

    fn run(t: &Tron<MemStore>, who: &Principal, ops: Value, key: &str) -> Committed {
        let p = t
            .plan(who, &ops, None)
            .unwrap_or_else(|r| panic!("{ops} refused: {:?}", r.problems));
        match t.apply(who, p.n, key) {
            Ok(Done::Applied(a)) => a.committed,
            other => panic!("{other:?}"),
        }
    }

    fn claim(t: &Tron<MemStore>, agent: &str, ids: &[u64], key: &str) -> String {
        let who = Principal::mcp(agent, format!("{agent}-s1"));
        match t.claim(&who, ids, 600_000, None, key) {
            Ok(Done::Applied(g)) => g.token,
            Ok(_) => panic!("claim was not applied"),
            Err(f) => panic!("claim refused: {}", f.message),
        }
    }

    fn ids(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    }

    fn real() -> Arc<Tron<MemStore>> {
        Arc::new(
            Tron::boot(
                MemStore::new(),
                flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
                TronConfig {
                    owner_verifier: Some(Arc::new(TestVerifier)),
                    ..TronConfig::default()
                },
                Arc::new(ManualClock::new(NOON)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        )
    }

    /// FT-2022: one store with every case, and Home, the bell, Now, Work and
    /// the brief name the same items.
    #[test]
    fn regression_2022_one_waiting_list() {
        let tron = real();
        let agent = Principal::mcp("claude", "s1");
        let c = run(
            &tron,
            &agent,
            json!([
                {"op":"ask","fields":{"subject":"synthetic asked?","choices":["yes","no"]}},
                {"op":"create","kind":"question","fields":{"subject":"synthetic parked?"}},
                {"op":"ask","fields":{"subject":"synthetic put off?"}},
                {"op":"ask","fields":{"subject":"synthetic cleared?"}},
                {"op":"create","kind":"task","fields":{"subject":"synthetic on him","status":"waiting","waiting_on":"owner: plug it in"}},
                {"op":"create","kind":"task","fields":{"subject":"synthetic typed wait","status":"todo"}},
                {"op":"create","kind":"idea","fields":{"subject":"synthetic parked idea","status":"parked","waiting_on":"owner"}},
                {"op":"create","kind":"task","fields":{"subject":"synthetic on a part","status":"waiting","waiting_on":"part"}}
            ]),
            "key-one-0001",
        );
        let id = |i: usize| c.created[i].0;
        run(
            &tron,
            &agent,
            json!([{"op":"update","id":display(id(2)),"expected_version":"v:1","set":{"start":"2999-01-01"}}]),
            "key-one-0002",
        );
        let core = Arc::new(Core::new(
            Arc::clone(&tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        ));
        let who = Ident::local(Some(Actor {
            agent: "desk-z".into(),
            session: "desk-z-s1".into(),
        }));
        let call = |tool: &str, args: Value| {
            let r = core.call(tool, args.as_object().cloned(), &who);
            assert!(!r.is_error.unwrap_or(false), "{tool}: {r:?}");
            r.structured_content.clone().unwrap_or(Value::Null)
        };
        let held = call(
            "claim",
            json!({"ids":[display(id(5))],"idempotency_key":"key-one-0003"}),
        );
        call(
            "release",
            json!({"claim": held["data"]["claim"], "token": held["data"]["token"],
                "disposition": "waiting",
                "wake": {"on":"flynn","ref":"a synthetic pick","then":"go on"},
                "idempotency_key": "key-one-0004"}),
        );
        let flynn = Principal::web_human("flynn", "portal:s-test-1");
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };
        // Home, Now, Work and the brief: the count and the items of each
        let screens = || {
            let digest = home(&tron);
            let needs = &digest["needs_flynn"];
            let now = crate::portal_now::StoreNow::new(Arc::clone(&core)).board();
            let work = StoreWork::new(tron.reader()).overview();
            let work = &work["waiting_on_flynn"];
            let brief = call("brief", json!({}));
            let of = |rows: &Value, key: &str| {
                let rows = rows.as_array().unwrap().iter();
                sorted(rows.map(|r| r[key].as_str().unwrap().to_owned()).collect())
            };
            let asks = &now["waiting_on_you"];
            [
                (needs["total"].clone(), of(&needs["rows"], "id")),
                (asks["count"].clone(), of(&asks["rows"], "item")),
                (work["total"].clone(), of(&work["rows"], "id")),
                (
                    brief["needs_flynn_total"].clone(),
                    of(&brief["needs_flynn"], "id"),
                ),
            ]
        };
        let want = sorted([0, 3, 4, 5].iter().map(|&i| display(id(i))).collect());
        let all = [(); 4].map(|()| (json!(4), want.clone()));
        assert_eq!(screens(), all, "Home, Now, Work, the brief");
        assert_eq!(bell(&tron), want);

        // Clear all empties the bell and changes nothing anywhere else
        let clear = json!([{"op":"mark_seen","all":true}]);
        tron.mark_seen_inline(&flynn, &clear, "key-one-0005")
            .unwrap();
        assert_eq!(screens(), all, "after Clear all");
        assert_eq!(bell(&tron), Vec::<String>::new());
    }

    /// FT-2022: a cleared notice returns when the ticket is released to him
    /// again with a new ask, which changes no version and adds no comment; and
    /// a wait tied to a question nobody asked is listed.
    #[test]
    fn regression_2022_a_new_ask_returns_and_an_unasked_question_hides_nothing() {
        let tron = real();
        let agent = Principal::mcp("claude", "s1");
        let c = run(
            &tron,
            &agent,
            json!([
                {"op":"create","kind":"task","fields":{"subject":"synthetic typed wait","status":"todo"}},
                {"op":"create","kind":"task","fields":{"subject":"synthetic tied to a draft","status":"todo"}},
                {"op":"create","kind":"question","fields":{"subject":"synthetic never asked?"}}
            ]),
            "key-two-0001",
        );
        let id = |i: usize| display(c.created[i].0);
        let core = Arc::new(Core::new(
            Arc::clone(&tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        ));
        let who = Ident::local(Some(Actor {
            agent: "desk-z".into(),
            session: "desk-z-s1".into(),
        }));
        let release = |item: String, on_ref: String, then: &str, key: &str| {
            let call = |tool: &str, args: Value| {
                let r = core.call(tool, args.as_object().cloned(), &who);
                assert!(!r.is_error.unwrap_or(false), "{tool}: {r:?}");
                r.structured_content.clone().unwrap_or(Value::Null)
            };
            let held = call(
                "claim",
                json!({"ids":[item],"idempotency_key":format!("{key}-claim")}),
            );
            call(
                "release",
                json!({"claim": held["data"]["claim"], "token": held["data"]["token"],
                    "disposition": "waiting",
                    "wake": {"on":"flynn","ref":on_ref,"then":then},
                    "idempotency_key": format!("{key}-release")}),
            );
        };
        release(id(0), "a synthetic pick".into(), "pick one", "key-two-0002");
        release(id(1), id(2), "say which", "key-two-0003");
        let both = vec![id(0), id(1)];
        assert_eq!(bell(&tron), both);

        let flynn = Principal::web_human("flynn", "portal:s-test-1");
        let clear = json!([{"op":"mark_seen","all":true}]);
        tron.mark_seen_inline(&flynn, &clear, "key-two-0004")
            .unwrap();
        assert_eq!(bell(&tron), Vec::<String>::new());
        release(
            id(0),
            "another synthetic pick".into(),
            "pick again",
            "key-two-0005",
        );
        assert_eq!(bell(&tron), vec![id(0)], "the new ask is back");
        let digest = home(&tron);
        let row = digest["needs_flynn"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == json!(id(0)))
            .unwrap();
        assert_eq!(
            (&row["ask"], &row["acts"]),
            (&json!("pick again"), &json!("later"))
        );
        // and can be cleared again, at the same version
        tron.mark_seen_inline(&flynn, &clear, "key-two-0006")
            .unwrap();
        assert_eq!(bell(&tron), Vec::<String>::new());
    }

    /// A ticket held by a question nobody asked, with no release: Now said it
    /// waits on him, and no list had it. The ticket list's rows say so too.
    #[test]
    fn regression_2010_an_unasked_question_and_a_typed_wait_need_him_everywhere() {
        use flynnos_portal_api::{IndexQuery, ItemIndex};
        let tron = real();
        let agent = Principal::mcp("claude", "s1");
        let c = run(
            &tron,
            &agent,
            json!([
                {"op":"create","kind":"task","fields":{"subject":"synthetic held","status":"todo"}},
                {"op":"create","kind":"question","fields":{"subject":"synthetic never asked?"}},
                {"op":"create","kind":"task","fields":{"subject":"synthetic typed","status":"todo"}}
            ]),
            "key-un-0001",
        );
        let id = |i: usize| display(c.created[i].0);
        let index = crate::portal_find::StoreIndex::new(tron.reader());
        let needs = |since| {
            let page = index.page(&IndexQuery {
                since,
                after: None,
                limit: 20,
            });
            let mut hit: Vec<String> = page
                .rows
                .iter()
                .filter(|r| r.needs_you)
                .map(|r| r.id.clone())
                .collect();
            hit.sort();
            hit
        };
        run(
            &tron,
            &agent,
            json!([{"op":"link","from":id(1),"to":id(0),"type":"blocks"}]),
            "key-un-0002",
        );
        assert_eq!(bell(&tron), vec![id(0)]);
        assert_eq!(needs(None), vec![id(0)]);

        // a release changes no item: a later page must still bring the row
        let head = index.head();
        let core = Arc::new(Core::new(
            Arc::clone(&tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        ));
        let who = Ident::local(Some(Actor {
            agent: "desk-z".into(),
            session: "desk-z-s1".into(),
        }));
        let call = |tool: &str, args: Value| {
            let r = core.call(tool, args.as_object().cloned(), &who);
            assert!(!r.is_error.unwrap_or(false), "{tool}: {r:?}");
            r.structured_content.clone().unwrap_or(Value::Null)
        };
        let held = call(
            "claim",
            json!({"ids":[id(2)],"idempotency_key":"key-un-0003"}),
        );
        call(
            "release",
            json!({"claim": held["data"]["claim"], "token": held["data"]["token"],
                "disposition": "waiting",
                "wake": {"on":"flynn","ref":"a synthetic pick","then":"pick one"},
                "idempotency_key": "key-un-0004"}),
        );
        assert_eq!(needs(Some(head)), vec![id(2)]);

        // clearing with what the page shows (version, comment, claim) holds
        let flynn = Principal::web_human("flynn", "portal:s-test-1");
        let digest = home(&tron);
        let row = digest["needs_flynn"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == json!(id(2)))
            .unwrap()
            .clone();
        let clear = |claim: u64, key: &str| {
            let (v, no) = (row["v"].clone(), id(2));
            let mut op = json!({"op":"mark_seen","items":{},"comments":{},"claims":{}});
            op["items"][&no] = v;
            op["comments"][&no] = json!(0);
            op["claims"][&no] = json!(claim);
            tron.mark_seen_inline(&flynn, &json!([op]), key).unwrap();
        };
        let wait = row["wait_no"].as_u64().unwrap();
        clear(wait - 1, "key-un-0005");
        assert!(bell(&tron).contains(&id(2)), "an older release was seen");
        clear(wait, "key-un-0006");
        assert_eq!(bell(&tron), vec![id(0)]);

        // answered, then handed to him again with no ask: the old one is gone
        tron.apply_inline(
            &flynn,
            &json!([{"op":"comment","id":id(2),"body":"picked, synthetic"}]),
            "key-un-0007",
        )
        .unwrap();
        run(
            &tron,
            &agent,
            json!([{"op":"update","id":id(2),"expected_version":row["v"],
                    "set":{"status":"waiting","waiting_on":"owner"}}]),
            "key-un-0008",
        );
        let digest = home(&tron);
        let rows = digest["needs_flynn"]["rows"].as_array().unwrap();
        let again = rows.iter().find(|r| r["id"] == json!(id(2))).unwrap();
        assert!(again.get("ask").is_none(), "{again}");
    }

    #[test]
    fn regression_2010_a_wake_note_is_not_on_homes_open_loops() {
        let tron = real();
        let agent = Principal::mcp("claude", "s1");
        run(
            &tron,
            &agent,
            json!([
                {"op":"create","kind":"open_loop","fields":{"text":"WAKE: the synthetic part arrives -> fit it","owes":"agent:claude"}},
                {"op":"create","kind":"open_loop","fields":{"text":"check the synthetic charger"}},
                {"op":"create","kind":"open_loop","fields":{"text":"WAKE: pick the synthetic colour","owes":"owner"}}
            ]),
            "key-loop-0001",
        );
        let loops = home(&tron)["open_loops"].clone();
        let mut texts: Vec<&str> = loops["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["text"].as_str().unwrap())
            .collect();
        texts.sort_unstable();
        assert_eq!(
            texts,
            ["check the synthetic charger", "pick the synthetic colour"]
        );
        assert_eq!(loops["total"], 2);
    }

    /// "Not now" ends by the day arriving, which changes no item: the row a
    /// device keeps says he is needed and carries `start` for the device to
    /// judge.
    #[test]
    fn regression_2010_a_put_off_typed_or_unasked_wait_comes_back_by_time_alone() {
        use flynnos_portal_api::{IndexQuery, ItemIndex};
        let tron = real();
        let agent = Principal::mcp("claude", "s1");
        let c = run(
            &tron,
            &agent,
            json!([
                {"op":"create","kind":"task","fields":{"subject":"synthetic held","status":"todo","start":"2999-01-01"}},
                {"op":"create","kind":"question","fields":{"subject":"synthetic never asked?"}},
                {"op":"create","kind":"task","fields":{"subject":"synthetic typed","status":"todo","start":"2999-01-01"}}
            ]),
            "key-day-0001",
        );
        let id = |i: usize| display(c.created[i].0);
        run(
            &tron,
            &agent,
            json!([{"op":"link","from":id(1),"to":id(0),"type":"blocks"}]),
            "key-day-0002",
        );
        let core = Arc::new(Core::new(
            Arc::clone(&tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        ));
        let who = Ident::local(Some(Actor {
            agent: "desk-z".into(),
            session: "desk-z-s1".into(),
        }));
        let call = |tool: &str, args: Value| {
            let r = core.call(tool, args.as_object().cloned(), &who);
            assert!(!r.is_error.unwrap_or(false), "{tool}: {r:?}");
            r.structured_content.clone().unwrap_or(Value::Null)
        };
        let held = call(
            "claim",
            json!({"ids":[id(2)],"idempotency_key":"key-day-0003"}),
        );
        call(
            "release",
            json!({"claim": held["data"]["claim"], "token": held["data"]["token"],
                "disposition": "waiting",
                "wake": {"on":"flynn","ref":"a synthetic pick","then":"pick one"},
                "idempotency_key": "key-day-0004"}),
        );
        // put off: not on today's list
        assert_eq!(bell(&tron), Vec::<String>::new());
        let page = crate::portal_find::StoreIndex::new(tron.reader()).page(&IndexQuery {
            since: None,
            after: None,
            limit: 20,
        });
        for ticket in [id(0), id(2)] {
            let row = page.rows.iter().find(|r| r.id == ticket).unwrap();
            assert!(row.needs_you, "{ticket}");
            assert_eq!(row.start.as_deref(), Some("2999-01-01"));
        }
    }

    /// A link changes no version, comment or release, and still rings again.
    #[test]
    fn regression_2010_a_new_unasked_question_brings_back_a_cleared_notice() {
        let tron = real();
        let agent = Principal::mcp("claude", "s1");
        let c = run(
            &tron,
            &agent,
            json!([
                {"op":"create","kind":"task","fields":{"subject":"synthetic held","status":"todo"}},
                {"op":"create","kind":"question","fields":{"subject":"synthetic first?"}},
                {"op":"create","kind":"question","fields":{"subject":"synthetic second?"}}
            ]),
            "key-ring-0001",
        );
        let id = |i: usize| display(c.created[i].0);
        let link = |q: usize, key: &str| {
            run(
                &tron,
                &agent,
                json!([{"op":"link","from":id(q),"to":id(0),"type":"blocks"}]),
                key,
            );
        };
        link(1, "key-ring-0002");
        let flynn = Principal::web_human("flynn", "portal:s-test-1");
        let row = home(&tron)["needs_flynn"]["rows"][0].clone();
        // what the page shows: version, comment number and wait number
        let mut op = json!({"op":"mark_seen","items":{},"comments":{},"claims":{}});
        op["items"][id(0)] = row["v"].clone();
        op["comments"][id(0)] = json!(0);
        op["claims"][id(0)] = json!(row["wait_no"].as_u64().unwrap_or(0));
        tron.mark_seen_inline(&flynn, &json!([op]), "key-ring-0003")
            .unwrap();
        assert_eq!(bell(&tron), Vec::<String>::new());
        link(2, "key-ring-0004");
        assert_eq!(bell(&tron), vec![id(0)]);
        // and it can be cleared again
        let clear = json!([{"op":"mark_seen","all":true}]);
        tron.mark_seen_inline(&flynn, &clear, "key-ring-0005")
            .unwrap();
        assert_eq!(bell(&tron), Vec::<String>::new());
    }

    /// A held ticket, its unasked question and a way to hand the ticket to him.
    struct Held {
        tron: Arc<Tron<MemStore>>,
        ticket: String,
        question: String,
    }

    impl Held {
        fn new() -> Self {
            let tron = real();
            let c = run(
                &tron,
                &Principal::mcp("claude", "s1"),
                json!([
                    {"op":"create","kind":"task","fields":{"subject":"synthetic held","status":"todo"}},
                    {"op":"create","kind":"question","fields":{"subject":"synthetic never asked?"}}
                ]),
                "key-held-0001",
            );
            Held {
                ticket: display(c.created[0].0),
                question: display(c.created[1].0),
                tron,
            }
        }

        fn link(&self) {
            run(
                &self.tron,
                &Principal::mcp("claude", "s1"),
                json!([{"op":"link","from":self.question,"to":self.ticket,"type":"blocks"}]),
                "key-held-0002",
            );
        }

        fn release(&self) {
            let core = Arc::new(Core::new(
                Arc::clone(&self.tron),
                flynnos_mcp::Config {
                    read_only: false,
                    human: false,
                    default_actor: None,
                    time_zone: HomeZone::default(),
                },
            ));
            let who = Ident::local(Some(Actor {
                agent: "desk-z".into(),
                session: "desk-z-s1".into(),
            }));
            let call = |tool: &str, args: Value| {
                let r = core.call(tool, args.as_object().cloned(), &who);
                assert!(!r.is_error.unwrap_or(false), "{tool}: {r:?}");
                r.structured_content.clone().unwrap_or(Value::Null)
            };
            let held = call(
                "claim",
                json!({"ids":[self.ticket],"idempotency_key":"key-held-0003"}),
            );
            call(
                "release",
                json!({"claim": held["data"]["claim"], "token": held["data"]["token"],
                    "disposition": "waiting",
                    "wake": {"on":"flynn","ref":"a synthetic pick","then":"pick one"},
                    "idempotency_key": "key-held-0004"}),
            );
        }

        /// The ticket's row on Home: what a page shows and clears.
        fn row(&self) -> Value {
            let digest = home(&self.tron);
            let rows = digest["needs_flynn"]["rows"].as_array().unwrap();
            let row = rows.iter().find(|r| r["id"] == json!(self.ticket));
            row.expect("on the list").clone()
        }

        fn clear(&self, row: &Value, wait_no: u64, key: &str) {
            let flynn = Principal::web_human("flynn", "portal:s-test-1");
            let mut op = json!({"op":"mark_seen","items":{},"comments":{},"claims":{}});
            op["items"][&self.ticket] = row["v"].clone();
            op["comments"][&self.ticket] = json!(0);
            op["claims"][&self.ticket] = json!(wait_no);
            self.tron
                .mark_seen_inline(&flynn, &json!([op]), key)
                .unwrap();
        }

        fn rings(&self) -> bool {
            bell(&self.tron).contains(&self.ticket)
        }
    }

    #[test]
    fn regression_2010_a_closed_question_does_not_silence_a_later_release() {
        let h = Held::new();
        h.link();
        let row = h.row();
        h.clear(&row, row["wait_no"].as_u64().unwrap(), "key-held-0005");
        assert!(!h.rings());
        run(
            &h.tron,
            &Principal::mcp("claude", "s1"),
            json!([{"op":"close","id":h.question,"expected_version":"v:1","resolution":"dropped","reason":"no longer needed"}]),
            "key-held-0006",
        );
        h.release();
        assert!(h.rings());
    }

    #[test]
    fn regression_2010_a_question_after_a_cleared_release_rings() {
        let h = Held::new();
        h.release();
        let row = h.row();
        h.clear(&row, row["wait_no"].as_u64().unwrap(), "key-held-0005");
        assert!(!h.rings());
        h.link();
        assert!(h.rings());
    }

    /// Two devices: one saw the question and not the release, the other the
    /// release and not the question. Between them he has seen both.
    #[test]
    fn regression_2010_marks_from_two_devices_merge_by_half() {
        let h = Held::new();
        h.link();
        let asked = h.row()["wait_no"].as_u64().unwrap();
        h.release();
        let row = h.row();
        let both = row["wait_no"].as_u64().unwrap();
        h.clear(&row, asked, "key-held-0005");
        assert!(h.rings(), "the release was not on that screen");
        h.clear(&row, both - asked, "key-held-0006");
        assert!(!h.rings());
    }

    fn home(tron: &Arc<Tron<MemStore>>) -> Value {
        crate::portal_home::StoreHome::new(
            Arc::clone(tron),
            Arc::new(recognizer::SystemStatus::platform()),
            flynnos_devices::health::Board::new(),
            flynnos_portal_api::BuildInfo {
                server: "flynnosd test".into(),
                web_dir: None,
            },
        )
        .digest(&flynnos_portal_api::DigestQuery::default())
    }

    /// The bell lists the rows that are not cleared.
    fn bell(tron: &Arc<Tron<MemStore>>) -> Vec<String> {
        home(tron)["needs_flynn"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["cleared"] != json!(true))
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn it_is_the_briefs_own_picture_over_real_tickets_and_claims() {
        let tron = real();
        let agent = Principal::mcp("claude", "s1");
        let c = run(
            &tron,
            &agent,
            json!([
                {"op":"create","kind":"task","as":"$a","fields":{"subject":"synthetic alpha","status":"todo"}},
                {"op":"create","kind":"task","as":"$b","fields":{"subject":"synthetic beta","status":"todo"}},
                {"op":"create","kind":"task","as":"$c","fields":{"subject":"synthetic gamma","status":"todo"}},
                {"op":"create","kind":"task","as":"$d","fields":{"subject":"synthetic delta","status":"todo","due":"2026-12-01"}},
                {"op":"create","kind":"task","as":"$e","fields":{"subject":"synthetic echo","status":"todo","due":"2026-12-07"}},
                {"op":"ask","fields":{"subject":"synthetic question?","choices":["yes","no"]}},
                {"op":"link","from":"$a","type":"blocks","to":"$b"}
            ]),
            "key-work-0001",
        );
        let id = |i: usize| c.created[i].0;
        assert_eq!(c.created[5].1, "question");
        // a roadmap: one project whose step tracks the gamma ticket
        let owner = tron
            .owner(
                &Principal::cli("flynn", "cli-1"),
                &OwnerProof {
                    key_id: "owner-key".into(),
                    signed: b"cli-1".to_vec(),
                    signature: b"ok".to_vec(),
                },
            )
            .expect("a valid proof");
        run(
            &tron,
            &owner,
            json!([
                {"op":"create","kind":"project","as":"$p","fields":{"name":"Synthetic project"}},
                {"op":"create","kind":"stage","as":"$s","parent":"$p","fields":{"name":"Synthetic stage","type":"software","status":"in_progress"}},
                {"op":"create","kind":"step","as":"$t","parent":"$s","fields":{"text":"Do the gamma","effort":2}},
                {"op":"track","step":"$t","item":display(id(2))}
            ]),
            "key-work-0002",
        );
        let token = claim(&tron, "agent-x", &[id(0)], "key-claim-0001");

        let o = StoreWork::new(tron.reader()).overview();

        // the same answers the MCP brief gives, from the same functions
        let core = Core::new(
            Arc::clone(&tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        );
        let who = Ident::local(Some(Actor {
            agent: "desk-z".into(),
            session: "desk-z-s1".into(),
        }));
        let b = core
            .call("brief", Some(serde_json::Map::new()), &who)
            .structured_content
            .unwrap();
        assert_eq!(ids(&o["next"]["rows"]), ids(&b["next"]));
        assert_eq!(ids(&o["blocked"]["rows"]), ids(&b["blocked"]));
        assert_eq!(ids(&o["waiting_on_flynn"]["rows"]), ids(&b["needs_flynn"]));
        assert_eq!(ids(&o["overdue"]["rows"]), ids(&b["overdue"]));
        assert_eq!(ids(&o["due_soon"]["rows"]), ids(&b["due_soon"]));
        let held: Vec<String> = b["in_progress"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| ids(&c["items"]))
            .collect();
        let shown: Vec<String> = o["working"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| ids(&c["items"]))
            .collect();
        assert_eq!(shown, held);

        // who is working on what
        let w = &o["working"][0];
        assert_eq!(w["agent"], "agent-x");
        assert_eq!(w["session"], "agent-x-s1");
        assert_eq!(w["items"][0]["id"], display(id(0)));
        assert_eq!(w["items"][0]["title"], "synthetic alpha");
        assert_eq!(w["expires_in_s"], 600);
        assert!(w["claim"].as_str().unwrap().starts_with("cl-"));
        // blocked, with the blocker; ready next; waiting on the owner; due
        assert_eq!(o["blocked"]["total"], 1);
        assert_eq!(o["blocked"]["rows"][0]["id"], display(id(1)));
        assert_eq!(
            o["blocked"]["rows"][0]["blocked_by"][0]["id"],
            display(id(0))
        );
        assert_eq!(o["blocked"]["rows"][0]["other_blockers"], 0);
        let next = ids(&o["next"]["rows"]);
        assert!(!next.contains(&display(id(0))) && !next.contains(&display(id(1))));
        assert!(next.contains(&display(id(2))));
        assert_eq!(ids(&o["waiting_on_flynn"]["rows"]), vec![display(id(5))]);
        assert_eq!(ids(&o["overdue"]["rows"]), vec![display(id(3))]);
        assert_eq!(o["overdue"]["rows"][0]["due"], "2026-12-01");
        assert_eq!(ids(&o["due_soon"]["rows"]), vec![display(id(4))]);
        // per project: the tracked ticket carries it and the card counts it
        let gamma = o["next"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == display(id(2)))
            .unwrap();
        assert_eq!(gamma["project"]["name"], "Synthetic project");
        assert_eq!(o["projects"][0]["name"], "Synthetic project");
        assert_eq!(o["projects"][0]["counts"]["next"], 1);
        assert_eq!(o["projects"][0]["counts"]["blocked"], 0);
        // real ages: when it was read, and when each item last changed
        assert_eq!(o["at_ms"], NOON);
        assert_eq!(gamma["updated_ms"], NOON);
        // never a claim token, nor its hash
        let text = o.to_string();
        assert!(!text.contains(&token) && !text.contains("token"));
    }

    #[test]
    fn an_empty_ledger_is_empty_groups_not_made_up_ones() {
        let tron = real();
        let o = StoreWork::new(tron.reader()).overview();
        assert_eq!(o["head"], 0);
        assert_eq!(o["working"], json!([]));
        assert_eq!(o["projects"], json!([]));
        for g in ["waiting_on_flynn", "blocked", "next", "overdue", "due_soon"] {
            assert_eq!(o[g], json!({"total": 0, "rows": []}), "{g}");
        }
        assert_eq!(o["at_ms"], NOON);
    }

    /// TestSchema plus a `person` kind and a `memo` kind whose title is
    /// sensitive.
    struct Hidden {
        inner: TestSchema,
        kinds: Vec<KindSpec>,
    }

    impl Hidden {
        fn new() -> Self {
            let inner = TestSchema::default();
            let mut kinds = inner.kinds().to_vec();
            kinds.push(KindSpec {
                name: "person".into(),
                prefix: "PE".into(),
                parent_kinds: vec![],
                fields: vec![FieldSpec::new(
                    "title",
                    FieldType::Text { max: 200 },
                    true,
                    "name",
                )],
            });
            kinds.push(KindSpec {
                name: "memo".into(),
                prefix: "FT".into(),
                parent_kinds: vec![],
                fields: vec![FieldSpec::new(
                    "title",
                    FieldType::Sensitive(Box::new(FieldType::Text { max: 200 })),
                    true,
                    "private title",
                )],
            });
            kinds.push(KindSpec {
                name: "draft".into(),
                prefix: "FT".into(),
                parent_kinds: vec![],
                fields: vec![FieldSpec::new(
                    "title",
                    FieldType::Text { max: 200 },
                    true,
                    "title",
                )],
            });
            Hidden { inner, kinds }
        }
    }

    impl Schema for Hidden {
        fn name(&self) -> &str {
            self.inner.name()
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.kinds
        }
        fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
            self.inner.link_types()
        }
        fn summary_fields(&self) -> &[&str] {
            self.inner.summary_fields()
        }
        /// An unconfirmed import: a draft is hidden everywhere.
        fn hidden_unless(&self, it: &ItemState) -> Option<String> {
            (it.kind == "draft").then(|| "unconfirmed".to_owned())
        }
    }

    #[test]
    fn people_and_sensitive_titles_never_appear_in_any_group() {
        let tron = Arc::new(
            Tron::boot(
                MemStore::new(),
                Plugins::schema_only(Arc::new(Hidden::new())),
                TronConfig::default(),
                Arc::new(ManualClock::new(NOON)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let me = Principal::human("flynn", "portal:test");
        let c = run(
            &tron,
            &me,
            json!([
                {"op":"create","kind":"task","as":"$a","fields":{"title":"synthetic alpha"}},
                {"op":"create","kind":"task","as":"$b","fields":{"title":"synthetic beta"}},
                {"op":"create","kind":"task","as":"$c","fields":{"title":"synthetic gamma"}},
                {"op":"create","kind":"person","as":"$p","fields":{"title":"synthetic person"}},
                {"op":"create","kind":"person","as":"$q","fields":{"title":"another synthetic person"}},
                {"op":"create","kind":"memo","as":"$s","fields":{"title":"secret-title-synthetic"}},
                {"op":"create","kind":"memo","as":"$t","fields":{"title":"other-secret-synthetic"}},
                {"op":"create","kind":"draft","as":"$d","fields":{"title":"unconfirmed-synthetic"}},
                {"op":"link","from":"$d","type":"blocks","to":"$b"},
                {"op":"link","from":"$a","type":"blocks","to":"$b"},
                {"op":"link","from":"$p","type":"blocks","to":"$b"},
                {"op":"link","from":"$a","type":"blocks","to":"$s"}
            ]),
            "key-hide-0001",
        );
        let id = |i: usize| c.created[i].0;
        // held: a task, a person and a memo
        let token = claim(&tron, "agent-x", &[id(2), id(3), id(5)], "key-claim-0002");

        let o = StoreWork::new(tron.reader()).overview();
        let text = o.to_string();
        for secret in [
            "synthetic person",
            "another synthetic person",
            "secret-title-synthetic",
            "other-secret-synthetic",
            "unconfirmed-synthetic",
            "PE-",
            token.as_str(),
            "token",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        // the claim shows its task and nothing else
        assert_eq!(o["working"][0]["items"].as_array().unwrap().len(), 1);
        assert_eq!(o["working"][0]["items"][0]["title"], "synthetic gamma");
        // blocked: the task, by the open task; the person blocker is counted
        // but never named; the memo (sensitive title) is not listed
        assert_eq!(o["blocked"]["total"], 1);
        assert_eq!(o["blocked"]["rows"][0]["title"], "synthetic beta");
        assert_eq!(
            ids(&o["blocked"]["rows"][0]["blocked_by"]),
            vec![display(id(0))]
        );
        assert_eq!(o["blocked"]["rows"][0]["other_blockers"], 2);
        // next: only the plain task; the unclaimed person and memo are left
        // out of the rows and of the count
        assert_eq!(ids(&o["next"]["rows"]), vec![display(id(0))]);
        assert_eq!(o["next"]["total"], 1);
    }
}
