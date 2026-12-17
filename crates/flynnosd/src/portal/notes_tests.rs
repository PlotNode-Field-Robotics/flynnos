//! FT-862: notes through the real runner and TRON, below the HTTP layer.
//! Flynn writes, pins and archives a note from the Portal; an agent writes a
//! note for him; `GET /api/v1/notes` filters by whose, tag, about and words;
//! one note carries its whole body, the notes about it and the tickets made
//! from its lines (FT-866); an agent cannot pin. Synthetic data only.

use super::*;
use crate::portal_notes::StoreNotes;
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_platform::HomeZone;
use flynnos_portal_api::{NoteQuery, NoteSource};
use flynnos_tron::interim::Done;
use flynnos_tron::{Tron, TronConfig};

const NOW: i64 = 1_800_000_000_000;
const SESSION: &str = "portal:s-notes-1";

// the file is a `#[cfg(test)]` module of portal.rs, but TRON's one-writer
// scan reads each file alone, so the kernel boot is marked here too
#[cfg(test)]
fn rig() -> TronCommands<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(NOW)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    TronCommands {
        core: Arc::new(Core::new(
            Arc::new(tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        )),
    }
}

/// The envelope the web app sends, run as the signed-in person.
fn send(c: &TronCommands<MemStore>, body: Value) -> CommandReply {
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    c.run_as("flynn", SESSION, env)
}

/// Plan then apply, as the web app's `saveOp` does.
fn plan_apply(c: &TronCommands<MemStore>, ops: Value, key: &str) -> CommandReply {
    let p = send(
        c,
        json!({"v": 1, "mode": "plan", "idempotency_key": format!("{key}-p"), "ops": ops}),
    );
    assert_eq!(p.status, StatusCode::OK, "{}", p.body);
    let plan_id = p.body["plan_id"].as_str().unwrap().to_owned();
    send(
        c,
        json!({"v": 1, "mode": "apply", "idempotency_key": key, "plan_id": plan_id}),
    )
}

/// An agent's plan and apply, straight through TRON (the MCP door).
fn agent_run(c: &TronCommands<MemStore>, ops: Value, key: &str) -> Result<(), String> {
    let who = Principal::mcp("helper-a", "s-agent-1");
    let tron = &c.core.tron;
    let p = tron
        .plan(&who, &ops, None)
        .map_err(|r| format!("{:?}", r.problems))?;
    match tron.apply(&who, p.n, key) {
        Ok(Done::Applied(_)) => Ok(()),
        Ok(other) => Err(format!("{other:?}")),
        Err(e) => Err(format!("{e:?}")),
    }
}

fn src(c: &TronCommands<MemStore>) -> StoreNotes<MemStore> {
    StoreNotes::new(c.core.tron.reader())
}

fn list(c: &TronCommands<MemStore>, q: NoteQuery) -> Value {
    src(c).list(&q)
}

fn ids(l: &Value) -> Vec<String> {
    l["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn flynn_writes_pins_and_archives_a_note_and_an_agent_writes_one_for_him() {
    let c = rig();
    // a ticket to write about
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-cap-0001",
        "ops": [{"op": "capture", "subject": "Synthetic shed ticket"}]}),
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let ft = r.body["created"][0].as_str().unwrap().to_owned();

    // Flynn's note from the Portal, about the ticket, with a tick list
    let r = plan_apply(
        &c,
        json!([{"op": "create", "kind": "note",
            "fields": {"body": "Shed list\n- [ ] measure the wall\n- [x] buy hooks",
                "tags": ["shed"], "source": "portal", "label": "owner"},
            "links": [{"type": "about", "to": ft}]}]),
        "k-note-0001",
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["created"], json!(["NT-1"]));

    // an agent's note for him, about his note
    agent_run(
        &c,
        json!([{"op": "create", "kind": "note",
            "fields": {"title": "Hooks found", "body": "Synthetic: the hooks are in bin 3.",
                "for": "flynn", "source": "mcp", "tags": ["shed"]},
            "links": [{"type": "about", "to": "NT-1"}]}]),
        "k-note-0002",
    )
    .unwrap();

    let all = list(&c, NoteQuery::default());
    assert_eq!(ids(&all), ["NT-2", "NT-1"]);
    let mine = &all["notes"][1];
    assert_eq!(mine["author"], "flynn");
    assert_eq!(mine["mine"], true);
    assert_eq!(mine["title"], Value::Null);
    assert_eq!(mine["first_line"], "Shed list");
    assert_eq!(mine["ticks"], json!({"done": 1, "all": 2}));
    assert_eq!(mine["about"][0]["id"], ft);
    assert_eq!(mine["about"][0]["title"], "Synthetic shed ticket");
    assert_eq!(all["notes"][0]["author"], "helper-a");
    assert_eq!(all["notes"][0]["mine"], false);
    assert_eq!(all["tags"], json!([{"tag": "shed", "count": 2}]));

    let who = |w: &str| {
        ids(&list(
            &c,
            NoteQuery {
                who: Some(w.into()),
                ..NoteQuery::default()
            },
        ))
    };
    assert_eq!(who("mine"), ["NT-1"]);
    assert_eq!(who("agents"), ["NT-2"]);
    assert_eq!(who("for_me"), ["NT-2"]);
    let about = |a: &str| {
        ids(&list(
            &c,
            NoteQuery {
                about: Some(a.into()),
                ..NoteQuery::default()
            },
        ))
    };
    assert_eq!(about(&ft), ["NT-1"]);
    assert_eq!(about("NT-1"), ["NT-2"]);
    assert!(about("FT-999").is_empty());
    let words = |q: &str| {
        ids(&list(
            &c,
            NoteQuery {
                q: Some(q.into()),
                ..NoteQuery::default()
            },
        ))
    };
    assert_eq!(words("MEASURE wall"), ["NT-1"]);
    assert!(words("measure bin").is_empty());

    // one note: its whole body, its versions and the agent's note about it
    let one = src(&c).note("NT-1").unwrap();
    assert_eq!(
        one["body"],
        "Shed list\n- [ ] measure the wall\n- [x] buy hooks"
    );
    assert_eq!(one["versions"], 1);
    assert_eq!(one["notes_about"][0]["id"], "NT-2");
    assert_eq!(one["sparked"], json!([]));

    // a ticket made from one line (FT-866): one plan, the note's text untouched
    let r = plan_apply(
        &c,
        json!([{"op": "create", "kind": "task", "as": "$t",
                "fields": {"subject": "measure the wall", "origin_note": "NT-1"}},
            {"op": "link", "from": "NT-1", "type": "sparked", "to": "$t",
                "anchor": {"quote": "- [ ] measure the wall"}}]),
        "k-note-0010",
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let made = r.body["created"][0].as_str().unwrap().to_owned();
    let one = src(&c).note("NT-1").unwrap();
    assert_eq!(
        one["body"],
        "Shed list\n- [ ] measure the wall\n- [x] buy hooks"
    );
    assert_eq!(one["versions"], 1);
    assert_eq!(one["sparked"][0]["id"], made);
    assert_eq!(one["sparked"][0]["title"], "measure the wall");
    assert_eq!(one["sparked"][0]["quote"], "- [ ] measure the wall");
    assert!(src(&c).note(&ft).is_none());
    assert!(src(&c).note("NT-9").is_none());

    // an agent cannot pin his note; Flynn can, in one guarded update
    let refused = agent_run(
        &c,
        json!([{"op": "update", "id": "NT-1", "expected_version": "v:1",
            "set": {"pinned": true}}]),
        "k-note-0003",
    );
    assert!(refused.is_err());
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-note-0004",
        "ops": [{"op": "update", "id": "NT-1", "expected_version": "v:1",
            "set": {"pinned": true}}]}),
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let all = list(&c, NoteQuery::default());
    assert_eq!(ids(&all), ["NT-1", "NT-2"]);
    assert_eq!(all["notes"][0]["pinned"], true);

    // archived: gone from the list, and the only one with archived=1
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-note-0005",
        "ops": [{"op": "update", "id": "NT-2", "expected_version": "v:1",
            "set": {"archived": true}}]}),
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(ids(&list(&c, NoteQuery::default())), ["NT-1"]);
    let archived = list(
        &c,
        NoteQuery {
            archived: true,
            ..NoteQuery::default()
        },
    );
    assert_eq!(ids(&archived), ["NT-2"]);
}
