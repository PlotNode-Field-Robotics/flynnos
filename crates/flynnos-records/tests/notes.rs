//! FT-860 (Notes N1, F-085): the kind `note` (`NT-n`). An agent writes a
//! note and links it to anything; `author` is the server's, from the
//! creating write; and Flynn's own words in a note are never changed by
//! anyone else (RL-18, RC-050). Every value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::ids::display;
use flynnos_items::store::{Committed, CounterRng};
use flynnos_tron::{
    ApplyErr, Done, OwnerProof, OwnerVerifier, Plugins, Principal, Tron, TronConfig,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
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

fn boot() -> Tron<MemStore> {
    Tron::boot(
        MemStore::new(),
        plugins(),
        TronConfig {
            owner_verifier: Some(Arc::new(Verifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(1_796_558_400_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

fn other_agent() -> Principal {
    Principal::mcp("helper", "s2")
}

/// Flynn signed in on the Portal.
fn flynn() -> Principal {
    Principal::web_human("flynn", "portal:s1")
}

fn owner(t: &Tron<MemStore>) -> Principal {
    let cli = Principal::cli("owner-cli", "cli-1");
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    t.owner(&cli, &proof).expect("a valid owner proof")
}

fn key() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("k-notes-{:06}", N.fetch_add(1, Ordering::Relaxed))
}

fn problems(ps: &[flynnos_items::schema::Problem]) -> String {
    ps.iter()
        .map(|p| {
            format!(
                "{} {} {} {} fix: {}",
                p.code,
                p.path,
                p.message,
                p.rule.as_deref().unwrap_or(""),
                p.fix.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn fail(e: ApplyErr) -> String {
    match e {
        ApplyErr::Failed { failure, .. } => {
            format!("{} {}", failure.message, problems(&failure.problems))
        }
        ApplyErr::Refused(r) => problems(&r.problems),
        other => format!("{other:?}"),
    }
}

/// Plan then apply; a refusal's text carries the code, the rule and the fix.
fn run(t: &Tron<MemStore>, who: &Principal, ops: Value) -> Result<Committed, String> {
    let p = t.plan(who, &ops, None).map_err(|r| problems(&r.problems))?;
    match t.apply(who, p.n, &key()) {
        Ok(Done::Applied(a)) => Ok(a.committed),
        Ok(other) => Err(format!("{other:?}")),
        Err(e) => Err(fail(e)),
    }
}

fn ok(r: Result<Committed, String>) -> Committed {
    r.unwrap_or_else(|e| panic!("refused: {e}"))
}

fn refused(r: Result<Committed, String>, needles: &[&str]) {
    let e = r.expect_err("it should have been refused");
    for n in needles {
        assert!(e.contains(n), "{n:?} not in: {e}");
    }
}

fn id(t: &Tron<MemStore>, s: &str) -> u64 {
    let schema = t.reader().schema().clone();
    flynnos_items::plan::parse_id(&*schema, s).unwrap()
}

fn ver(t: &Tron<MemStore>, s: &str) -> String {
    let n = id(t, s);
    t.reader().read(|v, _| format!("v:{}", v.items[&n].version))
}

fn field(t: &Tron<MemStore>, s: &str, f: &str) -> Value {
    let n = id(t, s);
    t.reader()
        .read(|v, _| v.items[&n].fields.get(f).cloned().unwrap_or(Value::Null))
}

fn upd(t: &Tron<MemStore>, s: &str, set: Value) -> Value {
    json!({"op":"update","id":s,"expected_version":ver(t,s),"set":set})
}

/// The computed `author` as a read shows it.
fn author(t: &Tron<MemStore>, s: &str) -> Value {
    let n = id(t, s);
    let schema = t.reader().schema().clone();
    t.reader()
        .read(|v, _| schema.computed(v, &v.items[&n], 0).get("author").cloned())
        .unwrap_or(Value::Null)
}

fn create_note(t: &Tron<MemStore>, who: &Principal, fields: Value) -> String {
    let c = ok(run(
        t,
        who,
        json!([{"op":"create","kind":"note","fields":fields}]),
    ));
    display(c.created[0].0)
}

/// An agent writes a note for Flynn and links it to a ticket with each of
/// the existing link types; the note is `NT-1`, its own record type, and
/// its author is the agent.
#[test]
fn an_agent_writes_a_note_and_links_it_to_a_ticket() {
    assert_eq!(flynnos_records::type_of("note"), Some("note"));
    assert_eq!(flynnos_records::class_of("note"), Some(1));
    let t = boot();
    let ft = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"task","fields":{"subject":"Synthetic shed task"}}]),
    ));
    let ft = display(ft.created[0].0);
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"note","fields":{
            "title":"Shed idea","body":"- [ ] measure the wall\n- [ ] buy hooks",
            "tags":["shed"],"for":"flynn","source":"mcp"},
            "links":[{"type":"about","to":ft}]}]),
    ));
    let nt = display(c.created[0].0);
    assert_eq!(nt, "NT-1");
    assert_eq!(author(&t, &nt), json!("claude"));
    assert_eq!(field(&t, &nt, "for"), json!("flynn"));
    for ty in ["relates", "references", "sparked"] {
        ok(run(
            &t,
            &agent(),
            json!([{"op":"link","from":nt,"type":ty,"to":ft}]),
        ));
    }
    // a note is about any item, a Codex article or another note too
    let cdx = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"article","fields":{"title":"Synthetic page"}}]),
    ));
    let cdx = display(cdx.created[0].0);
    let other = create_note(&t, &agent(), json!({"body":"second"}));
    for to in [&cdx, &other] {
        ok(run(
            &t,
            &agent(),
            json!([{"op":"link","from":nt,"type":"about","to":to}]),
        ));
    }
    let n = id(&t, &nt);
    let f = id(&t, &ft);
    t.reader().read(|v, _| {
        // relates is stored once, lower id first, so look both ways
        let tys: Vec<String> = v
            .links_out(n)
            .into_iter()
            .chain(v.backlinks(n))
            .filter(|l| l.to.to_string() == ft || l.from.to_string() == ft)
            .map(|l| l.ty.clone())
            .collect();
        for ty in ["about", "relates", "references", "sparked"] {
            assert!(tys.iter().any(|x| x == ty), "{ty} in {tys:?}");
        }
        assert!(!v.backlinks(f).is_empty());
    });
    // a ticket is still about an asset or a place only
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"link","from":ft,"type":"about","to":nt}]),
        ),
        &["about"],
    );
    // the shape: a body that is not blank, a one-line title, closed lists
    for bad in [
        json!({"title":"t"}),
        json!({"body":" \n "}),
        json!({"title":"two\nlines","body":"b"}),
        json!({"body":"b","for":"someone"}),
        json!({"body":"b","source":"import:apple-notes"}),
        json!({"body":"b","folder":"shop"}),
    ] {
        assert!(
            run(
                &t,
                &agent(),
                json!([{"op":"create","kind":"note","fields":bad}])
            )
            .is_err(),
            "{bad}"
        );
    }
    // @kinds names the computed author and the use
    let schema = t.reader().schema().clone();
    let reg = t
        .reader()
        .read(|v, _| schema.registry(v, 0, "@kinds"))
        .unwrap();
    let row = reg["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "note")
        .cloned()
        .unwrap();
    assert_eq!(row["prefix"], "NT");
    assert_eq!(row["type"], "note");
    assert_eq!(row["computed"], json!(["author"]));
    assert!(row["fields"].as_array().unwrap().contains(&json!("body*")));
}

/// Flynn's note keeps his words: an agent's change of its title or body is
/// refused with RC-050, saying why (RL-18) and what to do instead, on every
/// path; tags, archived, `for` and links stay the agent's to change, and
/// Flynn may change his own words.
#[test]
fn an_agent_cannot_edit_the_words_of_flynns_note() {
    let t = boot();
    let nt = create_note(
        &t,
        &flynn(),
        json!({"title":"Buy list","body":"- [ ] synthetic screws","label":"owner"}),
    );
    assert_eq!(author(&t, &nt), json!("flynn"));
    for who in [agent(), other_agent(), Principal::human("flynn", "h1")] {
        for set in [
            // a word change (a tick alone is allowed, FT-868)
            json!({"body":"- [ ] synthetic nails"}),
            json!({"body":"- [x] synthetic nails"}),
            json!({"title":"Shopping"}),
            json!({"title":"Shopping","tags":["shop"]}),
        ] {
            refused(
                run(&t, &who, json!([upd(&t, &nt, set)])),
                &["not_permitted", "RC-050", "RL-18", "write your own note"],
            );
        }
        refused(
            run(
                &t,
                &who,
                json!([{"op":"update","id":nt,"expected_version":ver(&t,&nt),"unset":["title"]}]),
            ),
            &["RC-050"],
        );
        refused(
            run(
                &t,
                &who,
                json!([{"op":"void","id":nt,"expected_version":ver(&t,&nt),"reason":"x"}]),
            ),
            &["RC-050"],
        );
        // apply with one inline update, no plan
        let inline = t.apply_inline(
            &who,
            &json!([upd(&t, &nt, json!({"body":"changed"}))]),
            &key(),
        );
        assert!(
            matches!(&inline, Err(e) if format!("{e:?}").contains("RC-050")),
            "{inline:?}"
        );
        // over a where
        refused(
            run(
                &t,
                &who,
                json!([{"op":"update","where":{"kinds":["note"],"filter":{"id":nt}},"set":{"body":"x"}}]),
            ),
            &["RC-050"],
        );
    }
    assert_eq!(field(&t, &nt, "body"), json!("- [ ] synthetic screws"));
    // the same words again are no edit; tags, archived and links are free
    ok(run(
        &t,
        &agent(),
        json!([upd(
            &t,
            &nt,
            json!({"body":"- [ ] synthetic screws","tags":["shop"],"archived":true})
        )]),
    ));
    let mine = create_note(&t, &agent(), json!({"body":"about his list"}));
    ok(run(
        &t,
        &agent(),
        json!([{"op":"link","from":mine,"type":"about","to":nt}]),
    ));
    // only Flynn pins, and only Flynn writes or changes the owner label
    refused(
        run(&t, &agent(), json!([upd(&t, &nt, json!({"pinned":true}))])),
        &["RC-051"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &nt, json!({"label":"relayed"}))]),
        ),
        &["RC-052"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"note","fields":{"body":"b","label":"owner"}}]),
        ),
        &["RC-052"],
    );
    // Flynn changes his own words and pins his note, on the Portal and as owner
    ok(run(
        &t,
        &flynn(),
        json!([upd(
            &t,
            &nt,
            json!({"body":"- [x] synthetic screws","pinned":true})
        )]),
    ));
    ok(run(
        &t,
        &owner(&t),
        json!([upd(&t, &nt, json!({"title":"Buy list (done)"}))]),
    ));
    assert_eq!(field(&t, &nt, "body"), json!("- [x] synthetic screws"));
    // a note the owner wrote from the CLI is his too
    let o = create_note(&t, &owner(&t), json!({"body":"owner words"}));
    assert_eq!(author(&t, &o), json!("flynn"));
    refused(
        run(&t, &agent(), json!([upd(&t, &o, json!({"body":"x"}))])),
        &["RC-050"],
    );
}

/// An agent's note is anyone's to change: its own writer, another agent and
/// Flynn. Its author stays the agent that wrote it.
#[test]
fn an_agent_may_edit_its_own_note() {
    let t = boot();
    let nt = create_note(
        &t,
        &agent(),
        json!({"title":"Draft","body":"first","for":"flynn","label":"relayed"}),
    );
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &nt, json!({"title":"Draft 2","body":"second"}))]),
    ));
    ok(run(
        &t,
        &other_agent(),
        json!([upd(&t, &nt, json!({"body":"third"}))]),
    ));
    ok(run(
        &t,
        &flynn(),
        json!([upd(&t, &nt, json!({"body":"fourth","pinned":true}))]),
    ));
    assert_eq!(field(&t, &nt, "body"), json!("fourth"));
    assert_eq!(field(&t, &nt, "title"), json!("Draft 2"));
    assert_eq!(author(&t, &nt), json!("claude"));
    ok(run(
        &t,
        &agent(),
        json!([{"op":"void","id":nt,"expected_version":ver(&t,&nt),"reason":"draft"}]),
    ));
}

/// `author` is never the caller's: sending it on a create or an update is
/// refused with a message that says the server sets it, so no agent can
/// pass its note off as Flynn's.
#[test]
fn a_caller_cannot_set_the_author() {
    let t = boot();
    for a in ["flynn", "claude"] {
        refused(
            run(
                &t,
                &agent(),
                json!([{"op":"create","kind":"note","fields":{"body":"b","author":a}}]),
            ),
            &["author is set by the server"],
        );
    }
    let nt = create_note(&t, &agent(), json!({"body":"b"}));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &nt, json!({"author":"flynn"}))]),
        ),
        &["author"],
    );
    // Flynn cannot send it either: it is worked out, not written
    refused(
        run(
            &t,
            &flynn(),
            json!([{"op":"create","kind":"note","fields":{"body":"b","author":"flynn"}}]),
        ),
        &["author is set by the server"],
    );
    assert_eq!(author(&t, &nt), json!("claude"));
    // an agent named like Flynn is still an agent: the guard does not apply
    let named = Principal::mcp("flynn", "s9");
    let fake = create_note(&t, &named, json!({"body":"not his"}));
    assert_eq!(author(&t, &fake), json!("agent:flynn"));
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &fake, json!({"body":"x"}))]),
    ));
}

/// FT-957: `source` portal and capture are Flynn's doors (RC-053). An agent's
/// note says mcp or nothing; it cannot claim portal or capture, nor move
/// Flynn's note off one. Flynn on the Portal writes portal.
#[test]
fn only_flynn_writes_a_portal_or_capture_source() {
    let t = boot();
    for s in ["portal", "capture"] {
        refused(
            run(
                &t,
                &agent(),
                json!([{"op":"create","kind":"note","fields":{"body":"b","for":"flynn","source":s}}]),
            ),
            &["RC-053"],
        );
    }
    let mine = create_note(&t, &agent(), json!({"body":"b","source":"mcp"}));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &mine, json!({"source":"portal"}))]),
        ),
        &["RC-053"],
    );
    let his = create_note(&t, &flynn(), json!({"body":"his","source":"portal"}));
    assert_eq!(field(&t, &his, "source"), json!("portal"));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &his, json!({"source":"mcp"}))]),
        ),
        &["RC-053"],
    );
    // tags on his note stay anyone's
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &his, json!({"tags":["shed"]}))]),
    ));
}

/// FT-1023: another kind that carries source portal does not turn into a
/// note by a kind change, which would make the note read as Flynn's door.
#[test]
fn a_kind_change_does_not_carry_a_portal_source_into_a_note() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"d","source":"portal"}}]),
    ));
    let d = display(c.created[0].0);
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &d, json!({"kind":"note","body":"b"}))]),
        ),
        &["RC-053"],
    );
}

/// FT-868 (Notes N9): an agent ticks a box in Flynn's note with the `tick`
/// op, and only that box's mark changes; any other change of his words is
/// still refused, a box flip beside it included.
#[test]
fn an_agent_ticks_a_box_in_flynns_note_and_only_the_box_changes() {
    let t = boot();
    let body = "Shed\n- [ ] measure the wall\n  * [x] buy hooks\nend";
    let nt = create_note(&t, &flynn(), json!({"body": body}));
    // tick line 2: the only byte that changes is its mark
    ok(run(
        &t,
        &agent(),
        json!([{"op":"tick","id":nt,"line":2,"reason":"measured it"}]),
    ));
    let after = field(&t, &nt, "body");
    assert_eq!(
        after,
        json!("Shed\n- [x] measure the wall\n  * [x] buy hooks\nend")
    );
    let diff: Vec<usize> = body
        .bytes()
        .zip(after.as_str().unwrap().bytes())
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(diff, vec![body.find("[ ]").unwrap() + 1]);
    assert_eq!(body.len(), after.as_str().unwrap().len());
    // untick line 3, by another agent
    ok(run(
        &t,
        &other_agent(),
        json!([{"op":"tick","id":nt,"line":3,"done":false,"reason":"hooks ran out"}]),
    ));
    assert_eq!(
        field(&t, &nt, "body"),
        json!("Shed\n- [x] measure the wall\n  * [ ] buy hooks\nend")
    );
    // nothing to tick: a line with no box, a box already so, no such line
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"tick","id":nt,"line":1,"reason":"r"}]),
        ),
        &["not a tick box"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"tick","id":nt,"line":2,"reason":"r"}]),
        ),
        &["ticked already"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"tick","id":nt,"line":9,"reason":"r"}]),
        ),
        &["not in the note"],
    );
    // a box flip with a word change beside it is still an edit of his words
    let cur = field(&t, &nt, "body");
    let edited = cur
        .as_str()
        .unwrap()
        .replace("* [ ] buy hooks", "* [x] buy nails");
    let mut op = upd(&t, &nt, json!({"body": edited}));
    op["reason"] = json!("r");
    refused(run(&t, &agent(), json!([op])), &["RC-050"]);
    // a tick only works on a note
    let ft = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"task","fields":{"subject":"Synthetic task"}}]),
    ));
    let ft = display(ft.created[0].0);
    assert!(run(&t, &agent(), json!([{"op":"tick","id":ft,"line":1}])).is_err());
}

/// FT-866 (Notes N7): an agent makes a ticket from one line of Flynn's
/// note in one plan: a create, and a sparked link from the note whose
/// anchor quotes the line. The note's text is byte for byte the same after.
#[test]
fn a_line_of_flynns_note_becomes_a_ticket_and_the_note_is_unchanged() {
    let t = boot();
    let body = "Shed\n- [ ] fix the gate latch\n- [ ] paint";
    let nt = create_note(&t, &flynn(), json!({"title": "Shed", "body": body}));
    let before = (field(&t, &nt, "title"), field(&t, &nt, "body"));
    let c = ok(run(
        &t,
        &agent(),
        json!([
            {"op":"create","kind":"task","as":"$t","fields":{"subject":"fix the gate latch","origin_note":nt}},
            {"op":"link","from":nt,"type":"sparked","to":"$t","anchor":{"quote":"- [ ] fix the gate latch"}}
        ]),
    ));
    let ft = c.created[0].0;
    assert_eq!((field(&t, &nt, "title"), field(&t, &nt, "body")), before);
    assert_eq!(field(&t, &nt, "body"), json!(body));
    let n = id(&t, &nt);
    t.reader().read(|v, _| {
        let l = v
            .links_out(n)
            .into_iter()
            .find(|l| l.ty == "sparked")
            .expect("a sparked link");
        assert_eq!(l.to.to_string(), display(ft));
        assert_eq!(l.anchor, Some(json!({"quote": "- [ ] fix the gate latch"})));
        assert_eq!(v.items[&ft].fields["origin_note"], json!(nt));
    });
    // an anchor still goes only on references and sparked links
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"link","from":nt,"type":"relates","to":display(ft),"anchor":{"quote":"x"}}]),
        ),
        &["takes no anchor"],
    );
}
