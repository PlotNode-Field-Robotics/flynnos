//! The read, brief and links friction batch (FT-406, FT-367, FT-360, FT-361),
//! through the MCP surface on the tickets plugin. Synthetic data only.

use crate::common::{RecordingDoor, agent, first_created};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
}

/// A quick capture on the tickets plugin (it takes `subject`).
fn cap(d: &RecordingDoor<'_>, subject: &str, key: &str) -> String {
    first_created(&d.ok(
        "apply",
        json!({"ops":[{"op":"capture","subject":subject}],"idempotency_key":key}),
    ))
}

/// The budget a brief with a cut model names for getting everything.
fn need_of(b: &serde_json::Value) -> usize {
    assert_eq!(b["model"], "model cut: get @kinds reads it", "{b}");
    b["cut_read"]["model"]["arguments"]["budget"]
        .as_u64()
        .unwrap_or_else(|| panic!("{}", b["cut_read"])) as usize
}

/// FT-406: a small budget gets a one-line pointer for `model` and the cut
/// names it; the default and a big budget keep the model text unchanged.
#[test]
fn a_small_budget_cuts_the_model_to_a_pointer() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let full = d.ok("brief", json!({}));
    let model = full["model"].as_str().unwrap().to_owned();
    // over BUDGET_MIN once the headroom is added, so the smallest budget cuts it
    assert!(model.len() > 600, "model too short: {}", model.len());
    assert!(!full["cut"].as_array().unwrap().contains(&json!("model")));

    let small = d.ok("brief", json!({"budget": 500}));
    // the pointer never varies (FT-1486); the budget is in `cut_read`
    assert_eq!(small["model"], "model cut: get @kinds reads it");
    assert_eq!(small["cut"][0], "model", "{}", small["cut"]);
    assert_eq!(small["model_v"], full["model_v"]);

    // the budget `cut_read` names is enough to get the text back
    let floor = need_of(&small);
    let again = d.ok("brief", json!({"budget": floor}));
    assert_eq!(again["model"], json!(model));
    let big = d.ok("brief", json!({"budget": 50000}));
    assert_eq!(big["model"], json!(model));
}

/// FT-1047: with a budget, the work lists come before the model text: a
/// budget that holds the model but not the lists gets the rows of next and
/// a pointer, and the pointer names a budget that brings both.
#[test]
fn a_mid_budget_fills_next_before_the_model() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    for i in 0..40 {
        cap(
            &d,
            &format!("work item number {i} with a longer title"),
            &format!("k-fr-1047-{i:02}"),
        );
    }
    let full = d.ok("brief", json!({"budget": 50000}));
    let model = full["model"].as_str().unwrap().to_owned();
    assert_eq!(full["cut"], json!([]), "{}", full["cut"]);
    let need = need_of(&d.ok("brief", json!({"budget": 500})));
    // a little under what brings everything: the lists win, the model waits
    let mid = d.ok("brief", json!({"budget": need - 150}));
    assert!(!mid["next"].as_array().unwrap().is_empty(), "{mid}");
    assert_eq!(mid["cut"][0], "model", "{}", mid["cut"]);
    // the budget the pointer names (from either call) brings everything
    let need = need_of(&mid).max(need);
    let again = d.ok("brief", json!({"budget": need}));
    assert_eq!(again["model"], json!(model), "{}", again["cut"]);
    assert_eq!(again["next"], full["next"]);
}

/// FT-1486: a ticket added between two budgeted briefs changes nothing
/// before `goal`, so a cached prefix holds through the rules.
#[test]
fn two_budgeted_briefs_share_the_bytes_before_goal() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let text = || {
        let r = c.call(
            "brief",
            json!({"budget": 500}).as_object().cloned(),
            &agent("desk"),
        );
        serde_json::to_value(&r.content[0]).unwrap()["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    cap(&d, "first synthetic item", "k-fr-1486-01");
    let a = text();
    cap(&d, "second synthetic item", "k-fr-1486-02");
    let b = text();
    let cut = a.find("\"goal\":").unwrap();
    assert!(a[..cut].contains("model cut: get @kinds reads it"), "{a}");
    assert_eq!(a[..cut], b[..cut]);
}

/// FT-367: find rows are flat (the requested fields beside id, kind, v);
/// get nests the same fields under `fields`.
#[test]
fn find_rows_are_flat_and_get_nests_the_fields() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = cap(&d, "flat row", "k-fr-0001");
    let f = d.ok(
        "find",
        json!({"queries":[{"fields":["subject"],"text":"flat"}]}),
    );
    let row = &f["results"][0]["rows"][0];
    assert_eq!(row["id"], json!(id));
    assert_eq!(row["subject"], "flat row", "{row}");
    assert!(row["v"].is_string() && row["kind"].is_string(), "{row}");
    assert!(row.get("fields").is_none(), "{row}");
    let g = d.ok("get", json!({"ids":[id]}));
    assert_eq!(g["items"][0]["fields"]["subject"], "flat row");
    assert!(g["items"][0].get("subject").is_none());
}

/// FT-360: wherever a feed says it has more, `next_since` is the marker to
/// send as `since` next, and it works.
#[test]
fn a_cut_feed_gives_next_since_that_pages_on() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    for i in 0..4 {
        cap(&d, &format!("item {i}"), &format!("k-ns-{i:04}"));
    }
    // history: follow next_since to the end; the pages join up to the whole feed
    let whole = d.ok("history", json!({"since": "m:none", "limit": 50}));
    let want: Vec<u64> = whole["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert!(want.len() >= 4, "{want:?}");
    let mut got: Vec<u64> = Vec::new();
    let mut since = "m:none".to_owned();
    for _ in 0..10 {
        let h = d.ok("history", json!({"since": since, "limit": 2}));
        got.extend(
            h["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["seq"].as_u64().unwrap()),
        );
        if h["truncated"] != true {
            break;
        }
        since = h["next_since"].as_str().unwrap().to_owned();
    }
    assert_eq!(got, want, "paging by next_since loses or repeats nothing");

    // brief changes: `more` and `next_since` agree, and history takes it
    let b = d.ok("brief", json!({"since": "m:0", "limit": 1}));
    let ch = &b["changes"];
    assert!(ch["total"].as_u64().unwrap() > 1, "{ch}");
    let ns = ch["next_since"].as_str().unwrap();
    assert_eq!(ch["more"], json!(true), "FT-412: more is a bool");
    assert_eq!(ch["more_call"]["arguments"]["since"], json!(ns));
    d.ok("history", json!({"since": ns, "limit": 50}));
    // from the very start, the marker is m:none
    let b0 = d.ok("brief", json!({"since": "m:none", "limit": 1}));
    assert_eq!(b0["changes"]["next_since"], "m:none", "{}", b0["changes"]);
    // nothing more: no next_since
    let b2 = d.ok("brief", json!({"since": "m:0", "limit": 50}));
    assert_eq!(b2["changes"]["more"], json!(false));
    assert!(
        b2["changes"].get("next_since").is_none(),
        "{}",
        b2["changes"]
    );
}

/// FT-361: `relates` is symmetric, stored once with the lower id first, and
/// reads the same from either end; a link moves neither end's version.
#[test]
fn relates_reads_from_both_ends_and_moves_no_version() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let a = cap(&d, "lower", "k-rl-0001");
    let b = cap(&d, "higher", "k-rl-0002");
    let va = d.ok("get", json!({"ids":[a]}))["items"][0]["v"].clone();
    let vb = d.ok("get", json!({"ids":[b]}))["items"][0]["v"].clone();
    // the caller names the higher id as the from end
    let plan = d.ok(
        "plan",
        json!({"ops":[{"op":"link","from":b,"type":"relates","to":a}]}),
    );
    let r = d.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-rl-0003"}),
    );
    // write-result/0.2: the touched items are `mws.items` (FT-349)
    let touched: Vec<&Value> = r["mws"]["items"].as_array().unwrap().iter().collect();
    assert!(touched.is_empty(), "{touched:?}");
    let ga = d.ok("get", json!({"ids":[a,b],"view":"work"}));
    let (la, lb) = (&ga["items"][0], &ga["items"][1]);
    assert_eq!(la["v"], va);
    assert_eq!(lb["v"], vb);
    // stored lower first: out on the lower item, in on the higher one
    assert_eq!(la["links"][0]["to"], json!(b), "{la}");
    assert_eq!(la["links"][0]["symmetric"], true);
    assert_eq!(lb["linked_from"][0]["from"], json!(a), "{lb}");
    assert_eq!(lb["linked_from"][0]["symmetric"], true);
    assert_eq!(lb["linked_from"][0]["says"], "relates to");
    // a directed type carries no such flag
    let plan = d.ok(
        "plan",
        json!({"ops":[{"op":"link","from":b,"type":"blocks","to":a}]}),
    );
    d.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-rl-0004"}),
    );
    let gb = d.ok("get", json!({"ids":[b],"view":"work"}));
    let out = gb["items"][0]["links"].as_array().unwrap();
    assert!(out.iter().all(|l| l.get("symmetric").is_none()), "{out:?}");
}
