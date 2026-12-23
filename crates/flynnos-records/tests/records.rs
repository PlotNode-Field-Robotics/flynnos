//! Stage 3 WP-A acceptance: the closed list of fifteen record types, flat
//! payloads, closed lists, decision numbers that survive, and the removed
//! ticket kind. Every value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::ids::{display, make_id};
use flynnos_items::plan::parse_id;
use flynnos_items::schema::{FieldType, Schema, validate_fields};
use flynnos_items::store::CounterRng;
use flynnos_records::types::{GRANDFATHERED, MAX_DEPTH, depth};
use flynnos_records::{RECORD_TYPES, RecordSchema, check_registry, type_of};
use flynnos_tron::{Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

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

fn boot() -> Tron<MemStore> {
    Tron::boot(
        MemStore::new(),
        plugins(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_558_400_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

/// T1: every registered kind belongs to a type and the list of types is the
/// fifteen, all of them present.
#[test]
fn every_kind_is_in_one_of_the_fifteen_types() {
    let p = plugins();
    let schema = p.schema().clone();
    check_registry(&*schema).unwrap();
    let seen: BTreeSet<&str> = schema
        .kinds()
        .iter()
        .map(|k| type_of(&k.name).expect(&k.name))
        .collect();
    let all: BTreeSet<&str> = RECORD_TYPES.into_iter().collect();
    assert_eq!(RECORD_TYPES.len(), 15);
    assert_eq!(all.len(), 15);
    assert_eq!(seen, all);
    // the removed ticket kind is gone, and a made-up kind is in no type
    assert!(
        schema
            .kind_for_prefix("FT")
            .is_some_and(|k| k.name != "decision")
    );
    assert!(
        schema
            .kinds()
            .iter()
            .filter(|k| k.prefix == "FT")
            .all(|k| k.name != "decision")
    );
    assert_eq!(type_of("gizmo"), None);
}

/// T1: a registry with a kind in no type is refused.
#[test]
fn a_kind_outside_the_types_is_refused() {
    struct Stray(Vec<flynnos_items::schema::KindSpec>);
    impl Schema for Stray {
        fn name(&self) -> &str {
            "stray/1"
        }
        fn kinds(&self) -> &[flynnos_items::schema::KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }
    let mut k = RecordSchema::default().kinds()[0].clone();
    k.name = "gizmo".into();
    let e = check_registry(&Stray(vec![k])).unwrap_err();
    assert!(e.contains("gizmo"), "{e}");
}

/// T2: no field of any registered kind nests deeper than two levels, except
/// the one grandfathered Codex field, which is listed by name.
#[test]
fn payloads_are_flat() {
    let p = plugins();
    let schema = p.schema().clone();
    let mut deep: Vec<String> = Vec::new();
    for k in schema.kinds() {
        for f in &k.fields {
            if depth(&f.ty) > MAX_DEPTH {
                deep.push(format!("{}.{}", k.name, f.name));
            }
        }
    }
    deep.sort();
    let mut allowed: Vec<String> = GRANDFATHERED.iter().map(|s| (*s).to_owned()).collect();
    allowed.sort();
    assert_eq!(deep, allowed, "fields with more than two levels");
    // the depth rule itself
    let s = FieldType::Text { max: 1 };
    assert_eq!(depth(&s), 1);
    assert_eq!(
        depth(&FieldType::TextList {
            max_items: 2,
            max_len: 2
        }),
        1
    );
}

fn enum_fields(ty: &FieldType) -> Option<&Vec<String>> {
    match ty {
        FieldType::Enum(v) => Some(v),
        FieldType::Sensitive(t) => enum_fields(t),
        _ => None,
    }
}

/// T3: every enum of every new kind accepts its values and refuses any
/// other.
#[test]
fn closed_lists_refuse_unknown_values() {
    let schema = RecordSchema::default();
    let mut n = 0;
    for k in schema.kinds() {
        for f in &k.fields {
            let Some(values) = enum_fields(&f.ty) else {
                continue;
            };
            n += 1;
            for v in values {
                let m = json!({ f.name.clone(): v }).as_object().unwrap().clone();
                let p = validate_fields(&schema, k, &m, "/f", false);
                assert!(p.is_empty(), "{}.{} = {v}: {p:?}", k.name, f.name);
            }
            let m = json!({ f.name.clone(): "nonsense" })
                .as_object()
                .unwrap()
                .clone();
            let p = validate_fields(&schema, k, &m, "/f", false);
            assert!(!p.is_empty(), "{}.{} took an unknown value", k.name, f.name);
        }
    }
    // decision status, words label, rule group, strength, state, goes_live,
    // instruction file, checkpoint by_kind, handoff state, loop state, plan
    assert!(n >= 11, "only {n} enums seen");
    // a nested enum in a list of objects is closed too
    let d = schema.kind("decision").unwrap();
    let bad = json!({"addenda":[{"title":"t","body":"b","at":"not a date"}]});
    let p = validate_fields(&schema, d, bad.as_object().unwrap(), "/f", false);
    assert!(!p.is_empty());
}

/// T3: nesting beyond the flat shape is refused (an object inside a list
/// item cannot even be spelled), and unknown fields are refused.
#[test]
fn unknown_and_too_long_values_are_refused() {
    let schema = RecordSchema::default();
    let r = schema.kind("rule").unwrap();
    let m = json!({"code":"RULE-S-01","group":"S","text":"x","strength":"safety",
        "scope":"all","decisions":["F-069.3"],"extra":1});
    assert!(!validate_fields(&schema, r, m.as_object().unwrap(), "/f", true).is_empty());
    let long = "x".repeat(301);
    let m = json!({"code":"RULE-S-01","group":"S","text":long,"strength":"safety",
        "scope":"all","decisions":["F-069.3"]});
    assert!(!validate_fields(&schema, r, m.as_object().unwrap(), "/f", true).is_empty());
    let ok = json!({"code":"RULE-S-01","group":"S","text":"short","strength":"safety",
        "scope":"all","decisions":["F-069.3"]});
    assert!(validate_fields(&schema, r, ok.as_object().unwrap(), "/f", true).is_empty());
}

/// T4: `F-58` and `F-058` are one id and display `F-058`; `FT-012` is still
/// refused; only F and D are padded.
#[test]
fn decision_ids_parse_and_display_padded() {
    let p = plugins();
    let s = p.schema().clone();
    let id = make_id("F", 58).unwrap();
    assert_eq!(parse_id(&*s, "F-58"), Ok(id));
    assert_eq!(parse_id(&*s, "F-058"), Ok(id));
    assert_eq!(display(id), "F-058");
    assert_eq!(parse_id(&*s, "D-7"), parse_id(&*s, "D-007"));
    assert_eq!(display(make_id("D", 176).unwrap()), "D-176");
    assert!(parse_id(&*s, "F-0058").is_err());
    assert!(parse_id(&*s, "F-000").is_err());
    assert!(parse_id(&*s, "F-0").is_err());
    assert!(parse_id(&*s, "FT-012").is_err());
    assert!(parse_id(&*s, "RL-05").is_err());
    assert!(parse_id(&*s, "FT-12").is_ok());
}

/// T5 (numbers only; the importer is a later package): creating decisions
/// in order through the kernel hands out exactly F-1, F-2, ... and D-1, ...
/// and the ticket kind `decision` is gone.
#[test]
fn decisions_keep_their_numbers_through_the_kernel() {
    let t = boot();
    // the importer: only it writes a legacy decision (FT-970)
    let who = Principal::mcp("importer", "s1");
    let run = |ops: Value, key: &str| {
        let p = t
            .plan(&who, &ops, None)
            .map_err(|r| format!("{:?}", r.problems));
        let p = p.unwrap();
        match t.apply(&who, p.n, key) {
            Ok(Done::Applied(a)) => a.committed,
            other => panic!("{other:?}"),
        }
    };
    let c = run(
        json!([
            {"op":"create","kind":"decision","fields":{"title":"first"}},
            {"op":"create","kind":"decision","fields":{"title":"second","status":"decided","decided_at":"2026-12-08",
                "words":"verbatim","words_label":"relayed"}},
            {"op":"create","kind":"legacy_decision","fields":{"title":"old one","heading":"D-001: old one"}},
            {"op":"create","kind":"rule","fields":{"code":"RULE-X-01","group":"S","text":"t",
                "strength":"must","scope":"all","decisions":["F-001"]}},
            {"op":"create","kind":"handoff","fields":{"objective":"carry on","remaining":["x"],"receiver":"any"}},
            {"op":"create","kind":"checkpoint","fields":{"summary":"s"}},
            {"op":"create","kind":"open_loop","fields":{"text":"owed","item":"F-1"}},
        ]),
        "k-records-0001",
    );
    let ids: Vec<String> = c.created.iter().map(|(id, _)| display(*id)).collect();
    assert_eq!(
        ids,
        ["F-001", "F-002", "D-001", "RL-1", "CP-1", "CP-2", "OL-1"],
        "{ids:?}"
    );
    let s = t.reader().schema().clone();
    let first = parse_id(&*s, "F-1").unwrap();
    t.reader().read(|v, _| {
        let it = v.items.get(&first).unwrap();
        assert_eq!(it.kind, "decision");
        // a new decision starts proposed
        assert_eq!(it.fields["status"], json!("proposed"));
    });
    // a decision is no longer a ticket: ticket fields are refused on it
    let p = t.plan(
        &who,
        &json!([{"op":"create","kind":"decision","fields":{"subject":"s"}}]),
        None,
    );
    assert!(p.is_err());
    // the ledger passes the start-up check
    t.reader()
        .read(|v, _| flynnos_records::check_view(v, &*s))
        .unwrap();
}

/// Class 2 records start proposed, and the owner-only confirm path is the next package's.
#[test]
fn class_two_records_start_proposed() {
    let t = boot();
    let who = Principal::mcp("claude", "s1");
    let p = t
        .plan(
            &who,
            &json!([
                {"op":"create","kind":"project","fields":{"name":"Rover"}},
                {"op":"create","kind":"instruction","fields":{"file":"RULES.md","code":"R1","md":"## R1\ntext"}}
            ]),
            None,
        )
        .unwrap();
    let Ok(Done::Applied(a)) = t.apply(&who, p.n, "k-records-0002") else {
        panic!("not applied");
    };
    t.reader().read(|v, _| {
        let pj = v.items.get(&a.committed.created[0].0).unwrap();
        assert_eq!(pj.fields["confirm"], json!("unconfirmed"));
        let ins = v.items.get(&a.committed.created[1].0).unwrap();
        assert_eq!(ins.fields["state"], json!("proposed"));
        assert_eq!(ins.fields["goes_live"], json!("on_confirm"));
    });
    assert_eq!(flynnos_records::class_of("rule"), Some(2));
    assert_eq!(flynnos_records::class_of("project"), Some(2));
    assert_eq!(flynnos_records::class_of("decision"), Some(1));
    assert_eq!(flynnos_records::class_of("gizmo"), None);
}

/// Masking works by field name across every kind (`Core::is_sensitive_name`),
/// so a name that is sensitive in one kind must be sensitive in all of them.
#[test]
fn a_sensitive_field_name_is_sensitive_in_every_kind() {
    let p = plugins();
    let schema = p.schema().clone();
    let mut sensitive: BTreeSet<String> = BTreeSet::new();
    for k in schema.kinds() {
        for f in &k.fields {
            if flynnos_items::schema::is_sensitive(&f.ty) {
                sensitive.insert(f.name.clone());
            }
        }
    }
    assert!(sensitive.contains("full_name"));
    for k in schema.kinds() {
        for f in &k.fields {
            if sensitive.contains(&f.name) {
                assert!(
                    flynnos_items::schema::is_sensitive(&f.ty),
                    "{}.{} is not sensitive, but the same name is in another kind",
                    k.name,
                    f.name
                );
            }
        }
    }
}

/// FT-381b and FT-381c: an addendum can hold its file position and verbatim
/// heading; a Ref field takes the padded form of a padded prefix.
#[test]
fn addenda_hold_pos_and_heading_and_refs_take_the_padded_form() {
    let schema = RecordSchema::default();
    let d = schema.kind("decision").unwrap();
    let ok = json!({"addenda":[{"title":"t","body":"b","pos":7,"heading":"## F-004 addendum"}]});
    assert!(validate_fields(&schema, d, ok.as_object().unwrap(), "/f", false).is_empty());
    let bad = json!({"addenda":[{"title":"t","body":"b","pos":"7"}]});
    assert!(!validate_fields(&schema, d, bad.as_object().unwrap(), "/f", false).is_empty());
    let ld = schema.kind("legacy_decision").unwrap();
    for g in ["D-6", "D-006"] {
        let m = json!({"group_of": g});
        let p = validate_fields(&schema, ld, m.as_object().unwrap(), "/f", false);
        assert!(p.is_empty(), "{g}: {p:?}");
    }
    let m = json!({"group_of": "D-0006"});
    assert!(!validate_fields(&schema, ld, m.as_object().unwrap(), "/f", false).is_empty());
}

/// FT-677: a status update is a kind of the checkpoint type with its own
/// counter. It is written in one call with no plan, and can be corrected and
/// voided with its history kept.
#[test]
fn a_status_update_is_one_call_and_can_be_corrected() {
    assert_eq!(type_of("status_update"), Some("checkpoint"));
    let t = boot();
    let who = Principal::mcp("claude", "s1");
    let create = |fields: Value| json!([{"op":"create","kind":"status_update","fields":fields}]);
    let ok = create(
        json!({"title":"Shed wired","body":"- **Panel** in","health":"on_track",
        "items":["FT-1"]}),
    );
    let Ok(Done::Applied(a)) = t.apply_inline(&who, &ok, "k-status-0001") else {
        panic!("not applied");
    };
    let id = a.committed.created[0].0;
    assert_eq!(display(id), "SU-1");
    t.reader().read(|v, _| {
        let it = &v.items[&id];
        assert_eq!(it.created.agent, "claude");
        assert!(flynnos_records::corrected(it).is_none());
    });

    for (i, bad) in [
        json!({"title":"t"}),
        json!({"body":"b"}),
        json!({"title":" ","body":"b"}),
        json!({"title":"t","body":" \n "}),
        json!({"title":"two\nlines","body":"b"}),
        json!({"title":"t","body":"x".repeat(4001)}),
        json!({"title":"t","body":"b","health":"fine"}),
        json!({"title":"t","body":"b","items":["PE-1"]}),
        json!({"title":"t","body":"b","at":"2026-12-12"}),
        json!({"title":"t","body":"b","author":"flynn"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = t.apply_inline(&who, &create(bad.clone()), &format!("k-status-bad-{i}"));
        assert!(r.is_err(), "{bad}");
    }
    // a create with a link still goes through a plan, like any other
    let linked = json!([{"op":"create","kind":"status_update","as":"$s",
        "fields":{"title":"t","body":"b"}}]);
    assert!(t.apply_inline(&who, &linked, "k-status-0002").is_err());

    let fix = json!([{"op":"update","id":"SU-1","expected_version":"v:1",
        "set":{"title":"Shed half wired"}}]);
    assert!(matches!(
        t.apply_inline(&who, &fix, "k-status-0003"),
        Ok(Done::Applied(_))
    ));
    t.reader().read(|v, _| {
        assert_eq!(
            flynnos_records::corrected(&v.items[&id]).unwrap().agent,
            "claude"
        );
        assert_eq!(flynnos_records::status_updates(v, None).count(), 1);
        assert_eq!(flynnos_records::status_updates(v, Some(1)).count(), 0);
    });
    let p = t
        .plan(
            &who,
            &json!([{"op":"void","id":"SU-1","expected_version":"v:2","reason":"wrong"}]),
            None,
        )
        .unwrap();
    assert!(matches!(
        t.apply(&who, p.n, "k-status-0004"),
        Ok(Done::Applied(_))
    ));
    t.reader().read(|v, _| {
        assert_eq!(v.items[&id].history.len(), 3);
        assert_eq!(flynnos_records::status_updates(v, None).count(), 0);
    });
}

/// FT-715: a mark is its own type with its own counter, written in one call
/// and only by Flynn on the Portal. The shape of one is checked on a create
/// and on an update's merged fields.
#[test]
fn a_mark_is_written_in_one_call_by_flynn_and_checked() {
    assert_eq!(type_of("mark"), Some("mark"));
    assert_eq!(flynnos_records::class_of("mark"), Some(1));
    let t = boot();
    let flynn = Principal::web_human("flynn", "portal:s1");
    let create = |fields: Value| json!([{"op":"create","kind":"mark","fields":fields}]);
    let page = "gem:item-kind/bug";
    for (i, ok) in [
        json!({"target":page,"style":"yellow","quote":"synthetic words","before":"a","after":"b","section":"Fields"}),
        json!({"target":page,"style":"note","quote":"words","note":"why"}),
        json!({"target":page,"style":"page_note","note":"about the page"}),
        json!({"target":page,"style":"star"}),
        json!({"target":"gem:mcp-tool/apply","style":"underline","quote":"x"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = t.apply_inline(&flynn, &create(ok.clone()), &format!("k-mark-ok-{i}"));
        assert!(matches!(r, Ok(Done::Applied(_))), "{ok}");
    }
    t.reader().read(|v, _| {
        assert_eq!(flynnos_records::marks(v, None).count(), 5);
        assert_eq!(flynnos_records::marks(v, Some(page)).count(), 4);
        let newest = flynnos_records::marks(v, None).next().unwrap();
        assert_eq!(display(newest.id), "MK-5");
        assert_eq!(newest.created.agent, "flynn");
    });

    let long = |n: usize| "x".repeat(n);
    for (i, bad) in [
        json!({"style":"star"}),
        json!({"target":page}),
        json!({"target":"CDX-1","style":"star"}),
        json!({"target":"gem:item-kind","style":"star"}),
        json!({"target":"gem:../bug","style":"star"}),
        json!({"target":"https://example.test/a","style":"star"}),
        json!({"target":page,"style":"purple","quote":"w"}),
        json!({"target":page,"style":"yellow"}),
        json!({"target":page,"style":"yellow","quote":" "}),
        json!({"target":page,"style":"note","quote":"w"}),
        json!({"target":page,"style":"page_note"}),
        json!({"target":page,"style":"page_note","note":"n","quote":"w"}),
        json!({"target":page,"style":"star","quote":"w"}),
        json!({"target":page,"style":"yellow","quote":long(1001)}),
        json!({"target":page,"style":"yellow","quote":"w","before":long(121)}),
        json!({"target":page,"style":"yellow","quote":"w","after":long(121)}),
        json!({"target":page,"style":"yellow","quote":"w","section":long(201)}),
        json!({"target":page,"style":"page_note","note":long(4001)}),
        json!({"target":format!("gem:a/{}",long(210)),"style":"star"}),
        json!({"target":page,"style":"star","color":"red"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = t.apply_inline(&flynn, &create(bad.clone()), &format!("k-mark-bad-{i}"));
        assert!(r.is_err(), "{bad}");
    }

    // an update is checked as the whole record that results
    let fix = |id: &str, set: Value, v: u32| json!([{"op":"update","id":id,"expected_version":format!("v:{v}"),"set":set}]);
    let refused = |ops: Value, key: &str| t.apply_inline(&flynn, &ops, key).is_err();
    // MK-1 is yellow with a quote; MK-3 is a page note (no quote); MK-4 a star
    assert!(refused(
        fix("MK-1", json!({"style":"star"}), 1),
        "k-mark-upd-0"
    ));
    assert!(refused(
        fix("MK-1", json!({"style":"purple"}), 1),
        "k-mark-upd-1"
    ));
    assert!(refused(
        fix("MK-3", json!({"style":"yellow"}), 1),
        "k-mark-upd-2"
    ));
    assert!(refused(
        fix("MK-4", json!({"quote":"w"}), 1),
        "k-mark-upd-3"
    ));
    // taking the quote off a highlight, planned
    let unset = json!([{"op":"update","id":"MK-1","expected_version":"v:1","unset":["quote"]}]);
    assert!(t.plan(&flynn, &unset, None).is_err());
    // a change that keeps the record whole goes through
    assert!(matches!(
        t.apply_inline(
            &flynn,
            &fix("MK-1", json!({"style":"green"}), 1),
            "k-mark-upd-4"
        ),
        Ok(Done::Applied(_))
    ));
    assert!(refused(
        fix("MK-1", json!({"style":"page_note","note":"n"}), 2),
        "k-mark-upd-5"
    ));
}

/// FT-551: a decision says "supersedes"; the field is `amends`, and the
/// error says so.
#[test]
fn a_decision_supersedes_points_at_amends() {
    let schema = RecordSchema::default();
    let d = schema.kind("decision").unwrap();
    let m = json!({"supersedes": ["F-004"]});
    let p = validate_fields(&schema, d, m.as_object().unwrap(), "/f", false);
    assert_eq!(p.len(), 1, "{p:?}");
    let fix = p[0].fix.clone().unwrap_or_default();
    assert!(fix.contains("the field is amends"), "{fix}");
    assert!(fix.contains("fields of decision"), "{fix}");
}

/// FT-553: a rule's text is at most 300 characters, and the error says how
/// long it was; a bool field names the JSON value it wants.
#[test]
fn a_long_rule_text_says_how_long() {
    let schema = RecordSchema::default();
    let r = schema.kind("rule").unwrap();
    let m = json!({"text": "x".repeat(350)});
    let p = validate_fields(&schema, r, m.as_object().unwrap(), "/f", false);
    assert_eq!(p.len(), 1, "{p:?}");
    let fix = p[0].fix.clone().unwrap_or_default();
    assert!(fix.contains("350 characters, 50 over"), "{fix}");
}

/// FT-1125: a status update that puts work off with no ticket id on the line
/// is warned (the plan still stands); a line with an id is not.
#[test]
fn a_status_update_that_puts_work_off_gets_a_warning_not_a_refusal() {
    let t = boot();
    let who = Principal::mcp("claude", "s1");
    let plan = |body: &str| {
        t.plan(
            &who,
            &json!([{"op":"create","kind":"status_update","fields":{
                "title":"Done today","body":body}}]),
            None,
        )
        .expect("a warning never refuses")
    };
    let p = plan(
        "Fixed the pump test.\nWill do the rest tomorrow.\nLater: FT-9 covers the logs.\nTODO check the fan",
    );
    let w: Vec<_> = p
        .planned
        .warnings
        .iter()
        .filter(|w| w.code == "promise_without_ticket")
        .collect();
    assert_eq!(w.len(), 1, "{:?}", p.planned.warnings);
    assert!(w[0].message.contains("Will do the rest tomorrow."));
    assert!(w[0].message.contains("TODO check the fan"));
    assert!(!w[0].message.contains("FT-9"));
    let p = plan("Fixed the pump test.\nNext session is FT-9.");
    assert!(
        p.planned
            .warnings
            .iter()
            .all(|w| w.code != "promise_without_ticket")
    );
}

/// FT-1125: an open loop past its due date is in the brief; a future one and
/// a closed one are not.
#[test]
fn overdue_open_loops_are_in_the_brief() {
    let t = boot();
    let who = Principal::mcp("claude", "s1");
    let mk = |text: &str, due: &str| {
        let p = t
            .plan(
                &who,
                &json!([{"op":"create","kind":"open_loop","fields":{"text":text,"due":due}}]),
                None,
            )
            .unwrap();
        t.apply(&who, p.n, &format!("k-loop-{text}")).unwrap();
    };
    // the clock reads 2026-12-06
    mk("past due", "2026-12-01");
    mk("future", "2026-12-20");
    let schema = t.reader().schema().clone();
    let b = t.reader().read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["overdue_loops_total"], json!(1));
    assert_eq!(b["overdue_loops"][0]["text"], json!("past due"));
}

/// REC-16: a loop due today is not overdue in the evening, when the UTC date
/// is already tomorrow.
#[test]
fn a_loop_due_today_in_the_home_zone_is_not_overdue() {
    let mut b = Plugins::builder();
    b.add(flynnos_records::plugin_in(Arc::new(|_| -7 * 3600)))
        .unwrap();
    // 2026-12-07 01:00 UTC, 18:00 on the 6th at home
    let t = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_605_200_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let who = Principal::mcp("claude", "s1");
    for (text, due) in [("due today", "2026-12-06"), ("past due", "2026-12-05")] {
        let p = t
            .plan(
                &who,
                &json!([{"op":"create","kind":"open_loop","fields":{"text":text,"due":due}}]),
                None,
            )
            .unwrap();
        t.apply(&who, p.n, &format!("k-loop-{due}")).unwrap();
    }
    let schema = t.reader().schema().clone();
    let b = t.reader().read(|v, now| schema.brief(v, now, 10, None));
    assert_eq!(b["overdue_loops_total"], json!(1), "{b:?}");
    assert_eq!(b["overdue_loops"][0]["text"], json!("past due"));
}
