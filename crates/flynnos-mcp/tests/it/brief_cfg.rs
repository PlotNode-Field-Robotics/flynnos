//! `BriefCfg` filled from the `[sextant]` settings and the card key: the
//! values reach `brief`, a key signs the embedded card, no key leaves it
//! unsigned, and a forked hub reads the same settings and key from disk.

use disc_store_file::MemStore;
use flynnos_devices::secrets::SecretStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief_cfg::{BriefFile, KeyProblem, build, for_hub, load_key};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::card::{CardKey, Seed, verify_value};
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

fn key(byte: u8) -> CardKey {
    CardKey::from_seed(&Seed::from_bytes([byte; 32])).unwrap()
}

fn file() -> BriefFile {
    BriefFile {
        goal: "ship the glue".into(),
        budget_default: 3000,
        gate: GateMode::Enforce,
        principals: vec!["desk-a".into()],
        drift_quiet: 7,
        peers_window_min: 20,
        card_key: "sextant-card-key".into(),
        stale_after_min: 90,
        stale_after_events: 55,
        exempt_agents: vec!["runner".into()],
        prev_keys: vec![("k-00000001".into(), "cHVibGljLWtleS1vbmU=".into())],
        ..Default::default()
    }
}

fn card_prev(c: &Core<MemStore>, agent: &str) -> Value {
    let who = Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: format!("{agent}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    };
    let r = c.call("get", json!({"ids":["@card"]}).as_object().cloned(), &who);
    assert_ne!(r.is_error, Some(true));
    r.structured_content.unwrap()["items"][0]["fields"]["prev"].clone()
}

fn core(cfg: flynnos_mcp::brief::BriefCfg) -> Core<MemStore> {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let sx = Sextant::open(
        Box::new(MemOpStore::new(clock.clone())),
        clock,
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_sextant(Arc::new(sx))
    .with_brief_cfg(cfg)
}

fn brief(c: &Core<MemStore>, agent: &str) -> Value {
    brief_at(c, agent, Door::Local)
}

fn brief_at(c: &Core<MemStore>, agent: &str, door: Door) -> Value {
    let who = Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: format!("{agent}-conn"),
        }),
        door,
        scopes: None,
    };
    let r = c.call("brief", json!({}).as_object().cloned(), &who);
    assert_ne!(r.is_error, Some(true));
    r.structured_content.clone().unwrap()
}

#[test]
fn the_settings_reach_brief() {
    let c = core(build(&file(), None));
    let sc = brief(&c, "desk-a");
    assert_eq!(sc["goal"], "ship the glue");
    assert_eq!(sc["health"]["gate_mode"], "enforce");
    assert!(
        sc["health"].get("gate").is_none(),
        "the mode is not a gate problem (FT-435)"
    );
    assert_eq!(sc["actor"]["known"], true);
    assert_eq!(sc["card"]["goal"], "ship the glue");
    // a surface that is not listed is flagged
    let sc = brief(&c, "stranger");
    assert_eq!(sc["actor"]["known"], false);
    assert!(
        sc["health"]["why"]
            .to_string()
            .contains("unknown_principal")
    );
}

#[test]
fn the_settings_land_in_the_cfg() {
    let c = build(&file(), None);
    assert_eq!(c.budget_default, 3000);
    assert_eq!(c.drift_quiet, 7);
    assert_eq!(c.peers_window_min, 20);
    assert_eq!(c.principals, vec!["desk-a".to_string()]);
    assert!(c.card_key.is_none());
    assert_eq!(c.stale_after_min, 90);
    assert_eq!(c.stale_after_events, 55);
    assert_eq!(c.exempt_agents, vec!["runner".to_string()]);
    assert_eq!(c.prev_keys, file().prev_keys);
}

#[test]
fn the_replaced_keys_show_in_get_card() {
    let c = core(build(&file(), None));
    assert_eq!(
        card_prev(&c, "desk-a"),
        json!([{"kid": "k-00000001", "pubkey": "cHVibGljLWtleS1vbmU="}])
    );
    let none = core(build(&BriefFile::default(), None));
    assert_eq!(card_prev(&none, "desk-a"), json!([]));
}

#[test]
fn an_old_settings_file_without_the_new_fields_takes_the_defaults() {
    let old = r#"{"v":1,"goal":"g","budget_default":4000,"gate":"warn","principals":["desk-a"],"drift_quiet":5,"card_key":"sextant-card-key"}"#;
    let f = BriefFile::from_json(old);
    assert_eq!(f.goal, "g");
    assert_eq!(f.budget_default, 4000);
    assert_eq!(f.stale_after_min, 240);
    assert_eq!(f.stale_after_events, 200);
    assert!(f.exempt_agents.is_empty());
    assert!(f.prev_keys.is_empty());
    // wrong types and oversize key text are ignored, not fatal
    let odd = BriefFile::from_json(
        r#"{"stale_after_min":"x","exempt_agents":3,"prev":[{"kid":1},{"kid":"k","pubkey":"p"}]}"#,
    );
    assert_eq!(odd.stale_after_min, 240);
    assert!(odd.exempt_agents.is_empty());
    assert_eq!(odd.prev_keys, vec![("k".to_string(), "p".to_string())]);
    assert!(!file().to_json().contains("seed"));
}

#[test]
fn with_a_key_the_card_is_signed_and_verifies() {
    let k = key(5);
    let public = *k.public_key();
    let c = core(build(&file(), Some(Arc::new(k))));
    let sc = brief(&c, "desk-a");
    assert_eq!(sc["health"]["card"], "signed");
    assert!(sc["card"]["sig"].is_string());
    verify_value(&sc["card"], &public).unwrap();
}

#[test]
fn without_a_key_the_card_is_unsigned() {
    let c = core(build(&file(), None));
    let sc = brief(&c, "desk-a");
    assert_eq!(sc["health"]["card"], "unsigned");
    assert_eq!(sc["card"]["sig"], Value::Null);
}

#[test]
fn the_settings_file_round_trips_and_bad_values_take_defaults() {
    assert_eq!(BriefFile::from_json(&file().to_json()), file());
    let d = BriefFile::default();
    assert_eq!(BriefFile::from_json("not json"), d);
    let odd = BriefFile::from_json(r#"{"gate":"loud","budget_default":"x","card_key":""}"#);
    assert_eq!(odd, d);
    assert!(!file().to_json().contains("seed"));
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("flynnos-mcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(p.join("sextant")).unwrap();
    p
}

#[test]
fn a_forked_hub_reads_the_settings_file_and_the_key() {
    let data = tmp("hub-signed");
    std::fs::write(data.join("sextant/brief.json"), file().to_json()).unwrap();
    let store = SecretStore::open(data.join("secrets").join("values")).unwrap();
    let k = key(9);
    let kid = k.kid().to_string();
    let seed = Seed::from_bytes([9; 32]).expose_b64();
    store.add("sextant-card-key", "key", &seed).unwrap();
    let cfg = for_hub(&data);
    assert_eq!(cfg.budget_default, 3000);
    assert_eq!(cfg.gate, GateMode::Enforce);
    assert_eq!(cfg.stale_after_min, 90);
    assert_eq!(cfg.stale_after_events, 55);
    assert_eq!(cfg.exempt_agents, vec!["runner".to_string()]);
    assert_eq!(cfg.prev_keys, file().prev_keys);
    assert_eq!(
        cfg.card_key.as_ref().map(|k| k.kid().to_string()),
        Some(kid)
    );
    let sc = brief(&core(cfg), "desk-a");
    assert_eq!(sc["health"]["card"], "signed");
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn a_forked_hub_with_nothing_on_disk_uses_defaults_and_creates_nothing() {
    let data = tmp("hub-empty");
    let cfg = for_hub(&data);
    assert!(cfg.card_key.is_none());
    assert_eq!(cfg.budget_default, 8000);
    assert!(!data.join("secrets").exists());
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn a_bad_seed_is_unusable_and_the_problem_text_has_no_key() {
    let data = tmp("hub-bad");
    let store = SecretStore::open(data.join("secrets").join("values")).unwrap();
    store
        .add("sextant-card-key", "key", "not-a-seed-not-a-seed")
        .unwrap();
    let e = load_key(&store, "sextant-card-key").err().unwrap();
    assert!(matches!(e, KeyProblem::Unusable(_)));
    assert!(!format!("{e:?}").contains("not-a-seed"));
    assert_eq!(load_key(&store, "absent").err(), Some(KeyProblem::Missing));
    assert!(for_hub(&data).card_key.is_none());
    let _ = std::fs::remove_dir_all(&data);
}

/// R7 (FT-365): a remote grant's principal is known without being listed
/// (the list refuses `remote-` names); a local agent that is not listed
/// still is not.
#[test]
fn a_remote_grant_is_known_but_a_local_stranger_is_not() {
    let c = core(build(&file(), None));
    let sc = brief_at(&c, "remote-claude", Door::Remote);
    assert_eq!(sc["actor"]["known"], true);
    assert!(
        !sc["health"]["why"]
            .to_string()
            .contains("unknown_principal"),
        "{}",
        sc["health"]
    );
    // the name alone is not enough on the local door
    let sc = brief_at(&c, "remote-claude", Door::Local);
    assert_eq!(sc["actor"]["known"], false);
    // a remote door with a non-grant name is not known either
    let sc = brief_at(&c, "stranger", Door::Remote);
    assert_eq!(sc["actor"]["known"], false);
    let sc = brief_at(&c, "stranger", Door::Local);
    assert!(
        sc["health"]["why"]
            .to_string()
            .contains("unknown_principal")
    );
}

fn who(agent: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: format!("{agent}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

/// Create one task as `agent`; returns its id.
fn make_task(c: &Core<MemStore>, agent: &str) -> String {
    let ident = who(agent);
    let ops = json!({"ops":[{"op":"create","kind":"task","as":"$t","fields":{"title":format!("by {agent}"),"status":"todo"}}]});
    let p = c.call("plan", ops.as_object().cloned(), &ident);
    assert_ne!(p.is_error, Some(true), "{:?}", p.structured_content);
    let plan_id = p.structured_content.unwrap()["plan_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let a = c.call(
        "apply",
        json!({"plan_id": plan_id, "idempotency_key": format!("k-prov-{agent}")})
            .as_object()
            .cloned(),
        &ident,
    );
    assert_ne!(a.is_error, Some(true), "{:?}", a.structured_content);
    let f = c.call(
        "find",
        json!({"queries":[{"text": format!("by {agent}")}]})
            .as_object()
            .cloned(),
        &ident,
    );
    f.structured_content.unwrap()["results"][0]["rows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn any_agent_name_is_labelled_agent_in_get_and_brief() {
    // only desk-a is listed: the others are unknown principals (gate off so
    // the writes need no orient first)
    let f = BriefFile {
        gate: GateMode::Off,
        ..file()
    };
    let c = core(build(&f, None));
    let names = ["desk-a", "remote-claude", "claude", "stranger"];
    let ids: Vec<(String, String)> = names
        .iter()
        .map(|n| ((*n).to_owned(), make_task(&c, n)))
        .collect();
    let reader = who("desk-a");
    for (agent, id) in &ids {
        let r = c.call("get", json!({"ids":[id]}).as_object().cloned(), &reader);
        let sc = r.structured_content.unwrap();
        assert_eq!(sc["items"][0]["prov"], "agent", "get {agent}");
    }
    let sc = brief(&c, "desk-a");
    let recent = sc["changes"]["recent"].as_array().unwrap();
    for (agent, _) in &ids {
        let row = recent
            .iter()
            .find(|r| r["agent"] == agent.as_str())
            .unwrap_or_else(|| panic!("no row for {agent}"));
        assert_eq!(row["prov"], "agent", "brief {agent}");
    }
    // an unknown principal is a health note on its own brief, not a label
    let sc = brief(&c, "remote-claude");
    assert_eq!(sc["actor"]["known"], false);
    assert!(
        sc["health"]["why"]
            .to_string()
            .contains("unknown_principal")
    );
}

/// Stage 6: the SSH key settings survive the service writing brief.json and
/// a hub reading it back, names keep the config's rule, and the enforce
/// marker never lets a hub drop below enforce.
#[test]
fn ssh_key_settings_round_trip_and_fail_closed() {
    use flynnos_mcp::keyid::KeyMode;
    let fp = "SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0";
    let f = BriefFile {
        key_identity: KeyMode::Enforce,
        keys: vec![("code".into(), fp.into())],
        ..BriefFile::default()
    };
    let back = BriefFile::from_json(&f.to_json());
    assert_eq!(back.key_identity, KeyMode::Enforce);
    assert_eq!(back.keys, vec![("code".to_string(), fp.to_string())]);
    let cfg = flynnos_mcp::brief_cfg::build(&back, None);
    assert_eq!(cfg.keys.mode, KeyMode::Enforce);
    assert_eq!(cfg.keys.agent_of(fp), Some("code"));
    // reserved and case-variant names never come through the file
    let odd = format!(
        r#"{{"ssh_keys":{{"remote-x":"{fp}","Flynn":"{fp}","flynn":"{fp}","bad":"nope"}}}}"#
    );
    let got = BriefFile::from_json(&odd).keys;
    assert_eq!(got, vec![("flynn".to_string(), fp.to_string())]);
    // fail closed: the marker lifts a missing or warn file to enforce
    let floor = flynnos_mcp::brief_cfg::enforce_floor(BriefFile::default(), true);
    assert_eq!(floor.key_identity, KeyMode::Enforce);
    assert!(floor.keys.is_empty());
    let none = flynnos_mcp::brief_cfg::enforce_floor(BriefFile::default(), false);
    assert_eq!(none.key_identity, KeyMode::Warn);
}

/// A synthetic PERISCOPE state file (`example/app`, team `core`): one merge
/// noticed, main red, one run going, one open PR.
fn periscope_state() -> Value {
    json!({
        "periscope": 2,
        "repos": [{"repo": "example/app", "team": "core", "main": "main"}],
        "state": {"example/app": {
            "polled": 9_990_000, "error": null,
            "open_prs": [{"pr": 4, "title": "open thing", "author": "bot", "branch": "b-4",
                          "draft": false, "updated": 9_000_000, "refs": []}],
            "runs": [{"id": 1, "workflow": "ci", "status": "in_progress"}],
        }},
        "main": {"example/app\u{1f}ci": {"red": true, "at": 9_990_000}},
        "sched": {"example/app\u{1f}nightly": {"bad": 3, "since": 9_000_000, "url": "",
                  "last": 9_900_000, "period": 86_400_000, "missing": false, "flagged": true}},
        "seen": ["example/app#3:merged"],
        "events": [{"repo": "example/app", "team": "core", "at": 9_980_000,
                    "seen": 9_990_000, "kind": "merged", "pr": 3,
                    "title": "glue lands", "refs": ["FT-7"]}],
    })
}

#[test]
fn brief_shows_github_from_periscope_state_and_omits_it_when_unset() {
    let data = tmp("periscope");
    let state = data.join("state.json");
    std::fs::write(&state, periscope_state().to_string()).unwrap();
    let f = BriefFile {
        periscope_state: Some(state.clone()),
        ..file()
    };
    // the path survives the settings file the hub reads
    assert_eq!(BriefFile::from_json(&f.to_json()), f);
    let sc = brief(&core(build(&f, None)), "desk-a");
    let gh = &sc["github"];
    assert!(gh.is_object(), "no github block: {sc}");
    assert!(gh["source"].as_str().unwrap().contains("outside text"));
    assert_eq!(gh["since"].as_array().unwrap().len(), 1);
    assert!(
        gh["since"][0]["line"]
            .as_str()
            .unwrap()
            .contains("PR #3 merged in app (core): glue lands")
    );
    assert_eq!(gh["main_red"], json!([{"repo": "app", "workflow": "ci"}]));
    // FT-1357: scheduled jobs beside main_red, which keeps its meaning
    assert_eq!(gh["scheduled_watched"], 1);
    assert_eq!(
        gh["scheduled_red"],
        json!([{"repo": "app", "workflow": "nightly", "kind": "red",
                "bad_in_row": 3, "since": 9_000_000, "missing": false}])
    );
    assert_eq!(gh["runs"], json!({"running": 1, "queued": 0}));
    assert_eq!(gh["open_prs_total"], 1);
    assert_eq!(gh["open_prs"][0]["pr"], 4);

    // unset: no block; set but missing or junk: no block, never an error
    assert!(
        brief(&core(build(&file(), None)), "desk-a")
            .get("github")
            .is_none()
    );
    let gone = BriefFile {
        periscope_state: Some(data.join("missing.json")),
        ..file()
    };
    assert!(
        brief(&core(build(&gone, None)), "desk-a")
            .get("github")
            .is_none()
    );
    std::fs::write(&state, "{junk").unwrap();
    assert!(
        brief(&core(build(&f, None)), "desk-a")
            .get("github")
            .is_none()
    );
    // a relative path in the settings file is ignored
    let rel = BriefFile::from_json(r#"{"periscope_state":"state.json"}"#);
    assert_eq!(rel.periscope_state, None);
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn brief_will_not_read_a_symlinked_oversize_or_non_file_state() {
    use flynnos_mcp::brief::{MAX_PERISCOPE_STATE, github_block, read_periscope_state};
    let data = tmp("periscope-safe");
    let real = data.join("real.json");
    std::fs::write(&real, periscope_state().to_string()).unwrap();
    assert!(github_block(&real, 0, 10_000_000).is_some());
    // a symlink to a good file is refused
    let link = data.join("state.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(github_block(&link, 0, 10_000_000).is_none());
    // a directory is not a state file
    assert!(read_periscope_state(&data).is_none());
    // an oversize file is refused without being read whole
    let big = data.join("big.json");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(MAX_PERISCOPE_STATE + 1).unwrap();
    assert!(read_periscope_state(&big).is_none());
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn brief_shows_only_cleaned_text_from_a_hostile_state() {
    use flynnos_mcp::brief::github_block;
    let data = tmp("periscope-evil");
    let state = data.join("state.json");
    let evil = "x\u{202e}\u{1b}[31m";
    let mut s = periscope_state();
    s["repos"] = json!([
        {"repo": "example/app", "team": evil, "main": "main"},
        {"repo": "../../etc/passwd", "team": "core"},
    ]);
    s["state"]["example/app"]["error"] = json!(evil);
    s["state"]["example/app"]["open_prs"][0]["title"] = json!(evil);
    s["events"][0]["title"] = json!(evil);
    std::fs::write(&state, s.to_string()).unwrap();
    let v = github_block(&state, 0, 10_000_000).unwrap();
    let text = v.to_string();
    assert!(
        !text.contains('\u{202e}') && !text.contains("\\u001b"),
        "{text}"
    );
    assert!(!text.contains("passwd"), "{text}");
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn a_small_budget_trims_the_github_lists() {
    let data = tmp("periscope-cut");
    let state = data.join("state.json");
    let mut s = periscope_state();
    s["state"]["example/app"]["open_prs"] = json!(
        (0..40)
            .map(|i| json!({"pr": 100 + i, "title": format!("a long open pull request title number {i}"),
                            "author": "bot", "branch": "b", "draft": false, "updated": 1, "refs": []}))
            .collect::<Vec<_>>()
    );
    std::fs::write(&state, s.to_string()).unwrap();
    let f = BriefFile {
        periscope_state: Some(state),
        ..file()
    };
    let c = core(build(&f, None));
    let r = c.call(
        "brief",
        json!({"budget": 500}).as_object().cloned(),
        &who("desk-a"),
    );
    let sc = r.structured_content.unwrap();
    assert!(
        sc["github"]["open_prs"].as_array().map_or(0, Vec::len) < 10,
        "{}",
        sc["github"]
    );
    assert!(sc["cut"].to_string().contains("github.open_prs"));
    // the total still says how many there are
    assert_eq!(sc["github"]["open_prs_total"], 40);
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn the_portal_origin_survives_the_settings_file_and_only_a_valid_one() {
    let f = BriefFile {
        portal_origin: Some("https://portal.example".into()),
        ..file()
    };
    let back = BriefFile::from_json(&f.to_json());
    assert_eq!(back, f);
    assert_eq!(
        build(&back, None).portal_origin.as_deref(),
        Some("https://portal.example")
    );
    // absent in an older file, and not written when unset
    assert_eq!(BriefFile::from_json("{}").portal_origin, None);
    assert!(!file().to_json().contains("portal_origin"));
    for bad in ["http://portal.example", "https://a/b", "https://", "5"] {
        let j = format!("{{\"portal_origin\":\"{bad}\"}}");
        assert_eq!(BriefFile::from_json(&j).portal_origin, None, "{bad}");
    }
}

/// Bosun (FT-1123): `check_live` lists a ticket whose merge the deployed
/// build holds while it is open, and nothing for a ticket that is not there.
#[test]
fn brief_lists_open_tickets_that_are_live_and_not_checked() {
    let data = tmp("check-live");
    let state = data.join("state.json");
    let mut st = periscope_state();
    let track = |ticket: &str, pr: u64, live: Value| {
        json!({"ticket": ticket, "repo": "example/app", "pr": pr,
               "sha": "abc0000000000000000000000000000000000001", "merged": 9_000_000,
               "live": live, "deployed": "def0000000000000000000000000000000000002"})
    };
    st["tracks"] = json!([
        track("FT-1", 5, json!(9_500_000)),
        // merged, deploy not there yet: not listed
        track("FT-2", 6, Value::Null),
        // live, but no such ticket: not listed
        track("FT-9", 7, json!(9_600_000)),
    ]);
    std::fs::write(&state, st.to_string()).unwrap();
    let f = BriefFile {
        periscope_state: Some(state.clone()),
        gate: GateMode::Off,
        ..file()
    };
    let c = core(build(&f, None));
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    let p = c.call(
        "plan",
        json!({"ops": [
            {"op": "create", "kind": "task", "fields": {"title": "one", "status": "todo"}},
            {"op": "create", "kind": "task", "fields": {"title": "two", "status": "todo"}}
        ]})
        .as_object()
        .cloned(),
        &who,
    );
    assert_ne!(p.is_error, Some(true), "{:?}", p.structured_content);
    let plan_id = p.structured_content.unwrap()["plan_id"].clone();
    let a = c.call(
        "apply",
        json!({"plan_id": plan_id, "idempotency_key": "key-live-0001"})
            .as_object()
            .cloned(),
        &who,
    );
    assert_ne!(a.is_error, Some(true), "{:?}", a.structured_content);
    let sc = brief(&c, "desk-a");
    let cl = &sc["check_live"];
    assert_eq!(cl["total"], 1, "{sc}");
    assert_eq!(cl["items"][0]["id"], "FT-1");
    assert_eq!(cl["items"][0]["pr"], "example/app#5");
    assert!(cl["note"].as_str().unwrap().contains("Bosun"));
    // no state file configured: no block
    assert!(
        brief(&core(build(&file(), None)), "desk-a")
            .get("check_live")
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&data);
}

/// FT-1130 (Bosun): the open-PR cap reaches the hub's settings file, is off
/// by default, and only a claim on a build ticket is refused (a task still
/// claims over the cap).
#[test]
fn the_open_pr_cap_survives_the_settings_file_and_spares_other_kinds() {
    assert_eq!(BriefFile::default().open_pr_cap, 0);
    assert!(!BriefFile::default().to_json().contains("open_pr_cap"));
    let data = tmp("pr-cap");
    let state = data.join("state.json");
    let mut st = periscope_state();
    let pr = |n: u64| {
        json!({"pr": n, "title": "t", "author": "bot", "branch": format!("b-{n}"),
                              "draft": false, "updated": 9_000_000, "refs": []})
    };
    st["state"]["example/app"]["open_prs"] = json!([pr(4), pr(5), pr(6)]);
    std::fs::write(&state, st.to_string()).unwrap();
    let f = BriefFile {
        periscope_state: Some(state),
        open_pr_cap: 1,
        gate: GateMode::Off,
        ..file()
    };
    assert_eq!(BriefFile::from_json(&f.to_json()), f);
    let cfg = build(&f, None);
    assert_eq!(cfg.open_pr_cap, 1);
    let c = core(cfg);
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    let call = |tool: &str, args: Value| {
        c.call(tool, args.as_object().cloned(), &who)
            .structured_content
            .unwrap()
    };
    let p = call(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha"}}]}),
    );
    let a = call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-cap-0001"}),
    );
    let id = a["data"]["created_ids"][0].clone();
    assert!(id.is_string(), "{a}");
    let r = call(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-cap-0002"}),
    );
    assert!(r["data"]["claim"].is_string(), "{r}");
    let _ = std::fs::remove_dir_all(&data);
}

/// FT-1466: a claim on a build whose answer was lost is sent again after the
/// pull requests passed the cap. It must get its token back, not a refusal.
#[test]
fn a_replayed_build_claim_is_not_refused_by_the_open_pr_cap() {
    let data = tmp("pr-cap-replay");
    let state = data.join("state.json");
    let mut st = periscope_state();
    std::fs::write(&state, st.to_string()).unwrap();
    let f = BriefFile {
        periscope_state: Some(state.clone()),
        open_pr_cap: 1,
        gate: GateMode::Off,
        ..file()
    };
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let c = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_brief_cfg(build(&f, None));
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    let call = |tool: &str, args: Value| {
        c.call(tool, args.as_object().cloned(), &who)
            .structured_content
            .unwrap()
    };
    let p = call(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"build","fields":{"subject":"first"}},
            {"op":"create","kind":"build","fields":{"subject":"second"}}
        ]}),
    );
    let a = call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-rep-0001"}),
    );
    let ids = a["data"]["created_ids"].clone();
    let claim = json!({"ids":[ids[0]],"ttl_s":600,"idempotency_key":"k-rep-0002"});
    let first = call("claim", claim.clone());
    assert!(first["data"]["token"].is_string(), "{first}");

    let pr = |n: u64| {
        json!({"pr": n, "title": "t", "author": "bot", "branch": format!("b-{n}"),
               "draft": false, "updated": 9_000_000, "refs": []})
    };
    st["state"]["example/app"]["open_prs"] = json!([pr(4), pr(5), pr(6)]);
    std::fs::write(&state, st.to_string()).unwrap();

    let again = call("claim", claim);
    assert_eq!(again["data"]["token"], first["data"]["token"], "{again}");
    // new build work is still refused
    let second = call(
        "claim",
        json!({"ids":[ids[1]],"ttl_s":600,"idempotency_key":"k-rep-0003"}),
    );
    assert_eq!(second["error"]["code"], "not_permitted", "{second}");
    let _ = std::fs::remove_dir_all(&data);
}
