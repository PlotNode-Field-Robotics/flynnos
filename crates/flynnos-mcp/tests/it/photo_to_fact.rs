//! Photo to fact (Portal stage 8, FT-292): an item with a photo is marked with
//! the tag `read-me`; an agent finds it with the ordinary `find` filter, reads
//! the file through `get`, fills fields with ordinary `update` ops, and clears
//! the mark. No new record type and no new op: the guesses are stamped as AI
//! guesses by the kernel because an agent wrote them. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugin, Plugins, Principal, RulePack, Tron, TronConfig};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

struct T {
    core: Core<MemStore>,
    dir: PathBuf,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig(tag: &str) -> T {
    let dir = std::env::temp_dir().join(format!("fmp2f-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("root")).unwrap();
    let mut b = Plugins::builder();
    b.add(Plugin {
        schema: Arc::new(TestSchema::default()),
        ops: vec![],
        rules: RulePack {
            plugin: "test",
            rules: vec![],
        },
    })
    .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_800_000_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_uploads(
        Uploads::new(
            dir.join("blobs"),
            &[dir.join("root")],
            None,
            flynnos_mcp::blobs::DEFAULT_QUOTA,
        )
        .unwrap(),
    );
    T { core, dir }
}

fn agent() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-s".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

impl T {
    fn ok(&self, name: &str, args: Value) -> Value {
        let r = self.core.call(name, args.as_object().cloned(), &agent());
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        assert!(!r.is_error.unwrap_or(false), "{name} failed: {sc}");
        sc
    }
    /// What the Portal does for "Read this for me": the tag op, written by a
    /// person signed in on the Portal (role human, channel web).
    fn flynn_marks(&self, ops: Value, key: &str) {
        let p = Principal::web_human("flynn", "portal:test");
        self.core.tron.apply_inline(&p, &ops, key).unwrap();
    }
    fn apply(&self, ops: Value, key: &str) -> Value {
        let p = self.ok("plan", json!({"ops": ops}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        )
    }
    /// The ids `find` returns for the marker filter.
    fn marked(&self) -> Vec<String> {
        let r = self.ok(
            "find",
            json!({"queries": [{"filter": {"tags": {"contains": "read-me"}}, "state": "open"}]}),
        );
        r["results"][0]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[test]
fn a_marked_photo_is_found_read_filled_as_a_guess_and_cleared() {
    let t = rig("flow");
    t.apply(
        json!([
            {"op":"create","kind":"task","fields":{"title":"generator nameplate"}},
            {"op":"create","kind":"task","fields":{"title":"unmarked chore","tags":["home"]}},
            {"op":"create","kind":"task","fields":{"title":"marked, but nothing to read"}}
        ]),
        "key-p2f-0001",
    );
    let up = t.ok(
        "upload",
        json!({"files": [{"base64": PNG_1X1, "filename": "plate.png"}], "idempotency_key": "key-p2f-0002"}),
    );
    let blob = up["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":blob,"filename":"plate.png"}]),
        "key-p2f-0003",
    );

    // nothing is marked yet
    assert!(t.marked().is_empty());

    // an agent cannot plant the mark: it is Flynn's request
    let (sc, err, _) = {
        let r = t.core.call(
            "plan",
            json!({"ops": [{"op":"tag","id":"FT-2","tags":["read-me"]}]})
                .as_object()
                .cloned(),
            &agent(),
        );
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
            r,
        )
    };
    assert!(err, "an agent added read-me: {sc}");
    assert!(sc.to_string().contains("not_permitted"), "{sc}");
    assert!(t.marked().is_empty());

    // the mark is the existing tag op; the Portal sends exactly this
    t.flynn_marks(
        json!([
            {"op":"tag","id":"FT-1","tags":["read-me"],"reason":format!("Read this for me: {blob}")},
            {"op":"tag","id":"FT-3","tags":["read-me"],"reason":"Read the files on this item for me"}
        ]),
        "key-p2f-0004",
    );
    // the plain find filter lists the marked items and no others
    assert_eq!(t.marked(), ["FT-1", "FT-3"]);

    // the agent reads: the item shows the photo as an attachment with a link
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    let a = &g["items"][0]["attachments"][0];
    assert_eq!(a["blob"], blob);
    assert_eq!(a["mime"], "image/png");
    // the row names the hash once; no second copy of it
    assert!(
        a.get("resource_link").is_none() && a.get("view").is_none(),
        "{a}"
    );

    // it fills what it read with an ordinary update, then clears the mark
    let v = g["items"][0]["v"].clone();
    t.apply(
        json!([
            {"op":"update","id":"FT-1","expected_version":v,"set":{"description":"Rated 3000 W, model SYN-3000 (read from the photo)"},
             "reason":"read from the nameplate photo"},
            {"op":"untag","id":"FT-1","tags":["read-me"],"reason":"read the photo"}
        ]),
        "key-p2f-0005",
    );
    assert_eq!(t.marked(), ["FT-3"]);

    // the write is the agent's: the history says who and the role the kernel
    // recorded, which the Portal turns into the dotted underline
    let h = t.ok("get", json!({"ids": ["FT-1"], "view": "history"}));
    let text = h.to_string();
    assert!(text.contains("desk-a"), "{text}");
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "full"}));
    assert_eq!(
        g["items"][0]["fields"]["description"],
        "Rated 3000 W, model SYN-3000 (read from the photo)"
    );
}
