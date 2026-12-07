//! WP-8a: `upload`, `attach` / `detach` through plan/apply, and attachment
//! rows with resource links on `get` (tickets-spec §6, §8).

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugin, Plugins, RulePack, Tron, TronConfig};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

struct T {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
    dir: PathBuf,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn plugins(blobs: bool) -> Plugins {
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
    if blobs {
        b.add(flynnos_tickets::blobs_plugin()).unwrap();
    }
    b.build()
}

fn t_with(tag: &str, blobs: bool) -> T {
    let dir = std::env::temp_dir().join(format!("fmatt-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("root")).unwrap();
    std::fs::create_dir_all(dir.join("outside")).unwrap();
    let clock = Arc::new(ManualClock::new(1_800_000_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        plugins(blobs),
        TronConfig::default(),
        clock.clone(),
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
    .with_uploads(Uploads::new(dir.join("blobs"), &[dir.join("root")]).unwrap());
    T { core, clock, dir }
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "a".into(),
            session: "a-s".into(),
        }),
        scopes: None,
    }
}

impl T {
    fn call(&self, name: &str, args: Value) -> (Value, bool, rmcp::model::CallToolResult) {
        let r = self.core.call(name, args.as_object().cloned(), &who());
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        (sc, r.is_error.unwrap_or(false), r)
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (sc, err, _) = self.call(name, args);
        assert!(!err, "{name} failed: {sc}");
        sc
    }
    fn apply(&self, ops: Value, key: &str) -> Value {
        let p = self.ok("plan", json!({"ops": ops}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        )
    }
    fn plan_err(&self, ops: Value) -> Value {
        let (sc, err, _) = self.call("plan", json!({"ops": ops}));
        assert!(err, "plan should be refused: {sc}");
        sc["error"]["problems"][0].clone()
    }
    fn seed(&self) {
        self.apply(
            json!([
                {"op":"create","kind":"task","as":"$a","fields":{"title":"one"}},
                {"op":"create","kind":"task","as":"$b","fields":{"title":"two"}},
                {"op":"create","kind":"task","fields":{"title":"three"}},
                {"op":"link","from":"$a","type":"blocks","to":"$b"}
            ]),
            "key-seed-0001",
        );
    }
}

fn upload_png(t: &T, key: &str) -> Value {
    t.ok(
        "upload",
        json!({"files": [{"base64": PNG_1X1, "filename": "dot.jpg"}], "idempotency_key": key}),
    )
}

#[test]
fn upload_sniffs_the_type_and_stores_the_same_bytes_once() {
    let t = t_with("once", true);
    let r = upload_png(&t, "key-up-000001");
    let b = &r["data"]["blobs"][0];
    let blob = b["blob"].as_str().unwrap().to_owned();
    assert!(blob.starts_with("blob:sha256:"));
    // named .jpg, sniffed from the bytes
    assert_eq!(b["mime"], "image/png");
    assert_eq!(b["existed"], false);
    assert_eq!(
        b["resource_link"],
        format!("flynn://blob/{}", blob.trim_start_matches("blob:"))
    );
    // a replay under the same key writes nothing new
    let again = upload_png(&t, "key-up-000001");
    assert_eq!(again["mws"]["replayed"], true);
    // the same bytes under a new key: recorded already, one file on disk
    let r2 = upload_png(&t, "key-up-000002");
    assert_eq!(r2["data"]["blobs"][0]["existed"], true);
    assert_eq!(t.core.store.read(|v, _| v.blobs.len()), 1);
    let files = walk(&t.dir.join("blobs").join("blobs"));
    assert_eq!(files, 1, "one blob file");
}

fn walk(p: &std::path::Path) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(p).unwrap() {
        let e = e.unwrap().path();
        n += if e.is_dir() { walk(&e) } else { 1 };
    }
    n
}

#[test]
fn same_file_on_two_tickets_is_one_blob_and_two_links_and_detach_starts_the_clock() {
    let t = t_with("two", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000010")["data"]["blobs"][0]["blob"]
        .as_str()
        .unwrap()
        .to_owned();
    let hash = blob.trim_start_matches("blob:sha256:").to_owned();
    let uploaded_at = t.core.store.read(|v, _| v.blobs[&hash].meta.t);
    // never attached: its cleanup clock runs from the upload
    assert_eq!(
        t.core.store.read(|v, _| v
            .unattached_blobs()
            .iter()
            .map(|(_, s)| *s)
            .collect::<Vec<_>>()),
        vec![uploaded_at]
    );
    let r = t.apply(
        json!([
            {"op":"attach","id":"FT-1","blob":blob,"filename":"wiring.png","caption":"the panel"},
            {"op":"attach","id":"FT-2","blob":blob,"filename":"same.png"}
        ]),
        "key-att-000001",
    );
    assert_eq!(r["mws"]["outcome"], "applied");
    let n = t.core.store.read(|v, _| {
        (
            v.blobs.len(),
            v.blob_attachments(&hash).len(),
            v.unattached_blobs().len(),
        )
    });
    assert_eq!(n, (1, 2, 0));
    // get: attachment rows plus one resource_link content block
    let (g, err, raw) = t.call("get", json!({"ids": ["FT-1"], "view": "work"}));
    assert!(!err);
    let a = &g["items"][0]["attachments"][0];
    assert_eq!(a["filename"], "wiring.png");
    assert_eq!(a["caption"], "the panel");
    assert_eq!(a["mime"], "image/png");
    assert_eq!(a["blob"], blob);
    let lk = a["lk"].as_str().unwrap().to_owned();
    let content = serde_json::to_value(&raw.content).unwrap();
    let links: Vec<&Value> = content
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "resource_link")
        .collect();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["uri"], format!("flynn://blob/sha256:{hash}"));
    assert_eq!(links[0]["mimeType"], "image/png");
    // detaching one link leaves the blob attached; the last one starts the clock
    t.clock.advance(60_000);
    t.apply(json!([{"op":"detach","link":lk}]), "key-det-000001");
    assert_eq!(t.core.store.read(|v, _| v.unattached_blobs().len()), 0);
    let lk2 =
        t.ok("get", json!({"ids": ["FT-2"], "view": "work"}))["items"][0]["attachments"][0]["lk"]
            .as_str()
            .unwrap()
            .to_owned();
    t.clock.advance(60_000);
    t.apply(json!([{"op":"detach","link":lk2}]), "key-det-000002");
    let left = t.core.store.read(|v, _| {
        v.unattached_blobs()
            .iter()
            .map(|(b, s)| (b.hash.clone(), *s))
            .collect::<Vec<_>>()
    });
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, hash);
    assert!(
        left[0].1 > uploaded_at + 100_000,
        "the clock restarted at the last detach"
    );
}

#[test]
fn an_attach_undoes_like_any_link() {
    let t = t_with("undo", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000060")["data"]["blobs"][0]["blob"].clone();
    let r = t.apply(
        json!([{"op":"attach","id":"FT-3","blob":blob,"filename":"a.png"}]),
        "key-att-000060",
    );
    let rc = r["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_owned();
    t.apply(json!([{"op":"undo","receipt":rc}]), "key-und-000060");
    let g = t.ok("get", json!({"ids": ["FT-3"], "view": "full"}));
    assert_eq!(g["items"][0]["attachments"], json!([]));
}

#[test]
fn attach_and_detach_refuse_what_they_should() {
    let t = t_with("refuse", true);
    t.seed();
    // a blob nobody uploaded
    let p = t.plan_err(json!([{"op":"attach","id":"FT-1","blob":format!("blob:sha256:{}", "0".repeat(64)),"filename":"x.png"}]));
    assert_eq!(p["code"], "not_found");
    // not a blob id
    let p = t.plan_err(json!([{"op":"attach","id":"FT-1","blob":"FT-2","filename":"x.png"}]));
    assert_eq!(p["path"], "/ops/0/blob");
    // a file name with a directory in it
    let blob = upload_png(&t, "key-up-000020")["data"]["blobs"][0]["blob"].clone();
    let p = t.plan_err(json!([{"op":"attach","id":"FT-1","blob":blob,"filename":"../x.png"}]));
    assert_eq!(p["path"], "/ops/0/filename");
    // detach of a link that is not an attachment
    let lk =
        t.ok("get", json!({"ids": ["FT-1"], "view": "work"}))["items"][0]["links"][0]["lk"].clone();
    let p = t.plan_err(json!([{"op":"detach","link":lk}]));
    assert_eq!(p["code"], "invalid_argument");
    assert!(p["fix"].as_str().unwrap().contains("unlink"));
}

#[test]
fn without_the_blob_plugin_attach_is_not_supported() {
    let t = t_with("noplugin", false);
    t.seed();
    let (sc, err, _) = t.call(
        "upload",
        json!({"files": [{"base64": PNG_1X1, "filename": "a.png"}], "idempotency_key": "key-up-000030"}),
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "not_supported");
    let p = t.plan_err(json!([{"op":"attach","id":"FT-1","blob":format!("blob:sha256:{}", "a".repeat(64)),"filename":"x.png"}]));
    assert_eq!(p["code"], "not_supported");
}

#[test]
fn path_uploads_only_from_under_the_roots() {
    let t = t_with("paths", true);
    let inside = t.dir.join("root").join("notes.txt");
    std::fs::write(&inside, b"plain text notes\n").unwrap();
    let outside = t.dir.join("outside").join("secret.txt");
    std::fs::write(&outside, b"not for upload\n").unwrap();
    let r = t.ok(
        "upload",
        json!({"files": [{"path": inside}], "idempotency_key": "key-up-000040"}),
    );
    assert_eq!(r["data"]["blobs"][0]["filename"], "notes.txt");
    assert_eq!(r["data"]["blobs"][0]["size"], 17);
    for (p, key) in [
        (outside.clone(), "key-up-000041"),
        // a .. walk out of the root
        (
            t.dir
                .join("root")
                .join("..")
                .join("outside")
                .join("secret.txt"),
            "key-up-000042",
        ),
    ] {
        let (sc, err, _) = t.call(
            "upload",
            json!({"files": [{"path": p}], "idempotency_key": key}),
        );
        assert!(err);
        assert_eq!(sc["mws"]["code"], "not_permitted", "{sc}");
    }
    // a symlink inside the root that points out of it
    #[cfg(unix)]
    {
        let link = t.dir.join("root").join("sneaky.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let (sc, err, _) = t.call(
            "upload",
            json!({"files": [{"path": link}], "idempotency_key": "key-up-000043"}),
        );
        assert!(err);
        assert_eq!(sc["mws"]["code"], "not_permitted");
    }
    // relative paths are refused
    let (sc, err, _) = t.call(
        "upload",
        json!({"files": [{"path": "notes.txt"}], "idempotency_key": "key-up-000044"}),
    );
    assert!(err);
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
}

#[test]
fn inline_files_over_one_mebibyte_are_refused() {
    let t = t_with("big", true);
    let big = "A".repeat(1_398_104);
    let (sc, err, _) = t.call(
        "upload",
        json!({"files": [{"base64": big, "filename": "big.bin"}], "idempotency_key": "key-up-000050"}),
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "payload_too_large", "{sc}");
    assert_eq!(t.core.store.read(|v, _| v.blobs.len()), 0);
}
