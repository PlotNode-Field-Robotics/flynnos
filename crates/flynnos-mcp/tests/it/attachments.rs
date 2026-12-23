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
    t_full(tag, blobs, None)
}

fn t_full(
    tag: &str,
    blobs: bool,
    previews: Option<Arc<dyn flynnos_mcp::blobs::PreviewSource>>,
) -> T {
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
    .with_uploads(
        Uploads::new(
            dir.join("blobs"),
            &[dir.join("root")],
            None,
            flynnos_mcp::blobs::DEFAULT_QUOTA,
        )
        .unwrap(),
    );
    let core = match previews {
        Some(p) => core.with_previews(p),
        None => core,
    };
    T { core, clock, dir }
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "a".into(),
            session: "a-s".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn remote() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-x".into(),
            session: "r".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: Some(flynnos_auth::ScopeSet::full_agent()),
    }
}

impl T {
    fn call(&self, name: &str, args: Value) -> (Value, bool, rmcp::model::CallToolResult) {
        self.call_as(name, args, &who())
    }
    fn call_as(
        &self,
        name: &str,
        args: Value,
        w: &Ident,
    ) -> (Value, bool, rmcp::model::CallToolResult) {
        let r = self.core.call(name, args.as_object().cloned(), w);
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
fn history_rows_of_a_file_say_its_name_and_what_was_done() {
    // FT-1005: attach, detach and revise rows name the file, not only its hash
    let t = t_with("hist", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000070")["data"]["blobs"][0]["blob"].clone();
    t.apply(
        json!([{"op":"attach","id":"FT-3","blob":blob,"filename":"panel.png"}]),
        "key-att-000070",
    );
    let lk =
        t.ok("get", json!({"ids": ["FT-3"], "view": "work"}))["items"][0]["attachments"][0]["lk"]
            .as_str()
            .unwrap()
            .to_owned();
    t.apply(json!([{"op":"detach","link":lk}]), "key-det-000070");
    let h = t.ok("history", json!({"id": "FT-3", "limit": 20}));
    let rows: Vec<&Value> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["link"]["type"] == "attachment")
        .collect();
    assert_eq!(rows.len(), 2, "{h}");
    let actions: Vec<&str> = rows.iter().map(|r| r["op"].as_str().unwrap()).collect();
    assert!(
        actions.contains(&"attach") && actions.contains(&"detach"),
        "{h}"
    );
    assert!(
        rows.iter().all(|r| r["link"]["filename"] == "panel.png"),
        "{h}"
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
    // FT-1014: an empty list is left out, in the full view too
    assert!(g["items"][0].get("attachments").is_none(), "{g}");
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

fn up_path(t: &T, p: &std::path::Path, key: &str) -> (Value, bool) {
    let (sc, err, _) = t.call(
        "upload",
        json!({"files": [{"path": p}], "idempotency_key": key}),
    );
    (sc, err)
}

/// The refusal for a path outside the roots is the same whatever is there,
/// and never repeats the path.
#[test]
fn outside_paths_get_one_answer_that_tells_nothing() {
    let t = t_with("oracle", true);
    let exists = t.dir.join("outside").join("real.txt");
    std::fs::write(&exists, b"x").unwrap();
    let missing = t.dir.join("outside").join("nothing-here.txt");
    let (a, ea) = up_path(&t, &exists, "key-up-000070");
    let (b, eb) = up_path(&t, &missing, "key-up-000071");
    assert!(ea && eb);
    assert_eq!(a["error"], b["error"], "same answer for a file and no file");
    assert!(!a.to_string().contains("real.txt"));
    assert!(!a.to_string().contains("outside"));
    // inside the roots, a missing file gets that same answer too
    let (c, _) = up_path(&t, &t.dir.join("root").join("gone.txt"), "key-up-000072");
    assert_eq!(c["error"], a["error"]);
}

#[cfg(unix)]
#[test]
fn a_linked_parent_directory_out_of_the_root_is_refused() {
    let t = t_with("parentlink", true);
    std::fs::write(t.dir.join("outside").join("secret.txt"), b"secret").unwrap();
    std::os::unix::fs::symlink(t.dir.join("outside"), t.dir.join("root").join("door")).unwrap();
    let (sc, err) = up_path(
        &t,
        &t.dir.join("root").join("door").join("secret.txt"),
        "key-up-000080",
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "not_permitted", "{sc}");
    // a linked directory that stays inside the root is fine
    std::fs::create_dir(t.dir.join("root").join("sub")).unwrap();
    std::fs::write(t.dir.join("root").join("sub").join("ok.txt"), b"fine").unwrap();
    std::os::unix::fs::symlink(
        t.dir.join("root").join("sub"),
        t.dir.join("root").join("alias"),
    )
    .unwrap();
    let (sc, err) = up_path(
        &t,
        &t.dir.join("root").join("alias").join("ok.txt"),
        "key-up-000081",
    );
    assert!(!err, "{sc}");
    assert_eq!(sc["data"]["blobs"][0]["filename"], "ok.txt");
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_hanging() {
    let t = t_with("fifo", true);
    let p = t.dir.join("root").join("pipe");
    let ok = std::process::Command::new("mkfifo")
        .arg(&p)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let start = std::time::Instant::now();
    let (sc, err) = up_path(&t, &p, "key-up-000090");
    assert!(err);
    assert_eq!(sc["mws"]["code"], "not_permitted", "{sc}");
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

/// Best effort: a file swapped for a link to outside the root while uploads
/// run is never stored from outside.
#[cfg(unix)]
#[test]
fn a_file_swapped_for_a_link_mid_flight_never_leaks() {
    let t = t_with("swap", true);
    let secret = t.dir.join("outside").join("secret.txt");
    std::fs::write(&secret, b"top secret bytes").unwrap();
    let secret_hash = flynnos_blobs::BlobId::of(b"top secret bytes").hex();
    let target = t.dir.join("root").join("swap.txt");
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flip = {
        let (stop, target, secret) = (stop.clone(), target.clone(), secret.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = std::fs::remove_file(&target);
                let _ = std::fs::write(&target, b"harmless");
                let _ = std::fs::remove_file(&target);
                let _ = std::os::unix::fs::symlink(&secret, &target);
            }
        })
    };
    for i in 0..200 {
        let _ = up_path(&t, &target, &format!("key-swap-{i:06}"));
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    flip.join().unwrap();
    assert!(!t.core.store.read(|v, _| v.blobs.contains_key(&secret_hash)));
    assert!(
        !t.dir
            .join("blobs")
            .join("blobs")
            .join("sha256")
            .join(&secret_hash[..2])
            .join(&secret_hash)
            .exists()
    );
}

#[test]
fn a_remote_caller_cannot_upload_by_path_but_can_send_base64() {
    let t = t_with("remote", true);
    let f = t.dir.join("root").join("a.txt");
    std::fs::write(&f, b"x").unwrap();
    let (sc, err, _) = t.call_as(
        "upload",
        json!({"files": [{"path": f}], "idempotency_key": "key-up-000100"}),
        &remote(),
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "not_permitted", "{sc}");
    let (sc, err, _) = t.call_as("upload", json!({"files": [{"base64": PNG_1X1, "filename": "a.png"}], "idempotency_key": "key-up-000101"}), &remote());
    assert!(!err, "{sc}");
}

#[test]
fn roots_may_not_be_slash_or_overlap_the_stores() {
    let d = std::env::temp_dir().join(format!("fmatt-roots-{}", std::process::id()));
    std::fs::create_dir_all(d.join("data").join("blobs")).unwrap();
    std::fs::create_dir_all(d.join("docs")).unwrap();
    let q = flynnos_mcp::blobs::DEFAULT_QUOTA;
    let blobs = d.join("data").join("blobs");
    let data = d.join("data");
    for bad in [PathBuf::from("/"), d.clone(), data.clone(), blobs.clone()] {
        assert!(
            Uploads::new(blobs.clone(), std::slice::from_ref(&bad), Some(&data), q).is_err(),
            "{}",
            bad.display()
        );
    }
    assert!(Uploads::new(blobs.clone(), &[d.join("docs")], Some(&data), q).is_ok());
    let _ = std::fs::remove_dir_all(&d);
}

/// FT-1554: the store's use shows against its quota.
#[test]
fn system_shows_blob_usage_against_the_quota() {
    let t = t_with("usage", true);
    let blobs = || {
        let r = t.core.call(
            "get",
            json!({"ids":["@system"],"fields":["blobs"]})
                .as_object()
                .cloned(),
            &Ident::default(),
        );
        r.structured_content.unwrap()["items"][0]["fields"]["blobs"].clone()
    };
    let limit = flynnos_mcp::blobs::DEFAULT_QUOTA;
    assert_eq!(
        blobs(),
        json!({"used_bytes":0,"limit_bytes":limit,"pct":0.0})
    );
    let r = t.core.call(
        "upload",
        json!({"files":[{"text":"12345","filename":"a.txt"}],"idempotency_key":"k-usage-0001"})
            .as_object()
            .cloned(),
        &Ident::default(),
    );
    assert_eq!(r.is_error, Some(false), "{:?}", r.structured_content);
    assert_eq!(blobs()["used_bytes"], 5);
}

#[test]
fn a_reused_key_stores_no_bytes() {
    let t = t_with("reuse", true);
    upload_png(&t, "key-up-000110");
    let other = "aGVsbG8gd29ybGQ=";
    let (sc, err, _) = t.call("upload", json!({"files": [{"base64": other, "filename": "h.txt"}], "idempotency_key": "key-up-000110"}));
    assert!(err);
    assert_eq!(sc["mws"]["code"], "idempotency_key_reused", "{sc}");
    let h = flynnos_blobs::BlobId::of(b"hello world").hex();
    assert!(
        !t.dir
            .join("blobs")
            .join("blobs")
            .join("sha256")
            .join(&h[..2])
            .join(&h)
            .exists()
    );
}

#[test]
fn hidden_characters_are_refused_in_names_and_captions() {
    let t = t_with("hidden", true);
    t.seed();
    for name in [
        "evil\u{202e}gnp.exe",
        "a\u{1b}[31m.png",
        "zw\u{200b}.png",
        "a/b.png",
    ] {
        let (sc, err, _) = t.call("upload", json!({"files": [{"base64": PNG_1X1, "filename": name}], "idempotency_key": "key-up-000120"}));
        assert!(err, "{name:?}");
        assert_eq!(sc["error"]["code"], "invalid_argument", "{name:?} {sc}");
    }
    let blob = upload_png(&t, "key-up-000121")["data"]["blobs"][0]["blob"].clone();
    let p = t.plan_err(json!([{"op":"attach","id":"FT-1","blob":blob,"filename":"ok.png","caption":"see \u{1b}[2J here"}]));
    assert_eq!(p["path"], "/ops/0/filename");
    let p = t.plan_err(json!([{"op":"link","from":"FT-1","type":"attachment","to":blob,"meta":{"filename":"x\u{2066}.png"}}]));
    assert_eq!(p["path"], "/ops/0/meta");
}

fn with_scopes(s: flynnos_auth::ScopeSet) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-y".into(),
            session: "r".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: Some(s),
    }
}

#[test]
fn resources_read_returns_the_stored_bytes_of_recorded_blobs_only() {
    use flynnos_mcp::blobs::ReadErr;
    let t = t_with("read", true);
    let r = upload_png(&t, "key-up-000130");
    let uri = r["data"]["blobs"][0]["resource_link"]
        .as_str()
        .unwrap()
        .to_owned();
    let png = flynnos_mcp::blobs::base64_decode(PNG_1X1).unwrap();
    let (mime, bytes) = t.core.read_blob(&uri, &who()).unwrap();
    assert_eq!(mime, "image/png");
    assert_eq!(bytes, png);
    // a read-only grant may read; a grant without read may not
    assert!(
        t.core
            .read_blob(&uri, &with_scopes(flynnos_auth::ScopeSet::read_only()))
            .is_ok()
    );
    assert_eq!(
        t.core
            .read_blob(&uri, &with_scopes(flynnos_auth::ScopeSet::new())),
        Err(ReadErr::NotPermitted)
    );
    // not a recorded blob, or not a blob URI: not found
    let other = format!("flynn://blob/sha256:{}", "0".repeat(64));
    for u in [
        other.as_str(),
        "flynn://blob/sha256:../../etc/passwd",
        "file:///etc/passwd",
        "flynn://blob/sha256:ABC",
    ] {
        assert_eq!(t.core.read_blob(u, &who()), Err(ReadErr::NotFound), "{u}");
    }
    // bytes on disk that no longer match the hash are never returned
    let hex = uri.trim_start_matches("flynn://blob/sha256:");
    let p = t
        .dir
        .join("blobs")
        .join("blobs")
        .join("sha256")
        .join(&hex[..2])
        .join(hex);
    let mut perm = std::fs::metadata(&p).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(&p, perm).unwrap();
    std::fs::write(&p, b"tampered").unwrap();
    assert!(matches!(
        t.core.read_blob(&uri, &who()),
        Err(ReadErr::Unavailable(_))
    ));
}

#[test]
fn resources_read_refuses_files_over_the_cap() {
    use flynnos_mcp::blobs::{MAX_READ, ReadErr};
    let t = t_with("readbig", true);
    let f = t.dir.join("root").join("big.bin");
    std::fs::write(&f, vec![7u8; MAX_READ as usize + 1]).unwrap();
    let r = t.ok(
        "upload",
        json!({"files": [{"path": f}], "idempotency_key": "key-up-000140"}),
    );
    let uri = r["data"]["blobs"][0]["resource_link"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        t.core.read_blob(&uri, &who()),
        Err(ReadErr::TooLarge(MAX_READ + 1))
    );
}

/// Upload `text` as `name` and attach it to `id`; returns (blob, LK).
fn attach_text(t: &T, id: &str, name: &str, text: &str, n: u32) -> (String, String) {
    let b64 = flynnos_mcp::blobs::base64_encode(text.as_bytes());
    let up = t.ok(
        "upload",
        json!({"files": [{"base64": b64, "filename": name}], "idempotency_key": format!("key-vup-{n:06}")}),
    );
    let blob = up["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    t.apply(
        json!([{"op":"attach","id":id,"blob":blob,"filename":name}]),
        &format!("key-vat-{n:06}"),
    );
    let g = t.ok("get", json!({"ids": [id], "view": "work"}));
    let lk = g["items"][0]["attachments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["blob"] == blob.as_str())
        .unwrap()["lk"]
        .as_str()
        .unwrap()
        .to_owned();
    (blob, lk)
}

fn view(t: &T, id: &str) -> Value {
    let g = t.ok("get", json!({"ids": [id]}));
    assert!(g["not_found"].is_null(), "{g}");
    g["items"][0]["fields"].clone()
}

/// The viewer's text side (F-024 phase 1): `get @view/...` shows a Markdown
/// attachment as it is; a save is `upload` + `revise`, tagged with the hash
/// it started from, and refused once the file has changed; undo puts the
/// old version back.
#[test]
fn a_markdown_attachment_is_viewed_and_revised_through_plan_apply() {
    let t = t_with("viewmd", true);
    t.seed();
    let (old, lk) = attach_text(&t, "FT-1", "notes.md", "# Pump\n\nCheck the valve.\n", 1);
    let hex = old.trim_start_matches("blob:sha256:");
    let f = view(&t, &format!("@view/sha256:{hex}"));
    assert_eq!(f["format"], "markdown");
    assert_eq!(f["text"], "# Pump\n\nCheck the valve.\n");
    assert_eq!(f["editable"], true);
    assert_eq!(f["attached"][0]["id"], "FT-1");
    assert_eq!(f["attached"][0]["lk"], lk);
    // a blob nobody recorded: not found
    let (g, err, _) = t.call(
        "get",
        json!({"ids": [format!("@view/sha256:{}", "0".repeat(64))]}),
    );
    assert!(err);
    assert_eq!(g["error"]["not_found"].as_array().unwrap().len(), 1, "{g}");
    // a bad id answers with the form of an @view id (FT-650), not not_found
    let f = view(&t, "@view/x");
    assert_eq!(f["view"]["kind"], "error");
    assert!(
        f["view"]["reason"]
            .as_str()
            .unwrap()
            .contains("@view/sha256:")
    );
    // a text file has no pages
    let f = view(&t, &format!("@view/sha256:{hex}/page/1"));
    assert_eq!(f["view"]["kind"], "error");

    // the save: upload the new text, then revise
    let b64 = flynnos_mcp::blobs::base64_encode(b"# Pump\n\nCheck the valve. Done.\n");
    let up = t.ok(
        "upload",
        json!({"files": [{"base64": b64, "filename": "notes.md"}], "idempotency_key": "key-vup-000002"}),
    );
    let new = up["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    let r = t.apply(
        json!([{"op":"revise","link":lk,"from":old,"blob":new}]),
        "key-rev-000001",
    );
    let receipt = r["data"]["ledger"]["receipt"].as_str().unwrap().to_owned();
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    let a = &g["items"][0]["attachments"];
    assert_eq!(a.as_array().unwrap().len(), 1, "{g}");
    assert_eq!(a[0]["blob"], new.as_str());
    assert_eq!(a[0]["filename"], "notes.md");
    let new_lk = a[0]["lk"].as_str().unwrap().to_owned();
    // the same save again, from the old hash: the file changed, refused
    let p = t.plan_err(json!([{"op":"revise","link":lk,"from":old,"blob":new}]));
    assert_eq!(p["code"], "conflict", "{p}");
    // the live link, but tagged with a hash it no longer holds
    let (other, _) = attach_text(&t, "FT-3", "other.md", "x\n", 3);
    let p = t.plan_err(json!([{"op":"revise","link":new_lk,"from":old,"blob":other}]));
    assert_eq!(p["code"], "conflict", "{p}");
    assert!(p["message"].as_str().unwrap().contains("changed"), "{p}");
    // nothing to save, and not a blob
    let p = t.plan_err(json!([{"op":"revise","link":new_lk,"from":new,"blob":new}]));
    assert_eq!(p["code"], "invalid_argument");
    let p = t.plan_err(json!([{"op":"revise","link":new_lk,"from":new,"blob":"FT-2"}]));
    assert_eq!(p["path"], "/ops/0/blob");
    // a link that is not an attachment
    let blk =
        t.ok("get", json!({"ids": ["FT-1"], "view": "work"}))["items"][0]["links"][0]["lk"].clone();
    let p = t.plan_err(json!([{"op":"revise","link":blk,"from":new,"blob":other}]));
    assert_eq!(p["code"], "invalid_argument");
    // undo: the old version is attached again
    t.apply(json!([{"op":"undo","receipt":receipt}]), "key-und-000070");
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    assert_eq!(g["items"][0]["attachments"][0]["blob"], old.as_str(), "{g}");
}

/// HTML is shown as sanitised Markdown, never as it is, and never editable
/// in phase 1. Without a worker (or on macOS) the view says why.
#[test]
fn html_is_sanitised_in_the_worker_or_not_shown() {
    let t = t_with("viewhtml", true);
    t.seed();
    let (b, _) = attach_text(
        &t,
        "FT-2",
        "manual.html",
        "<h1>Pump</h1><script>alert(1)</script><p>Turn it.</p>",
        4,
    );
    let hex = b.trim_start_matches("blob:sha256:");
    let f = view(&t, &format!("@view/sha256:{hex}"));
    assert_eq!(f["format"], "html");
    assert!(f["editable"].is_null());
    let text = f["text"].as_str().unwrap_or("");
    assert!(!text.contains("alert") && !text.contains("<h1>"), "{f}");
    if f["view"]["kind"] == "failed" {
        assert_eq!(f["renders"], false, "{f}");
        eprintln!("no preview worker here: {}", f["view"]["reason"]);
    } else {
        assert_eq!(text, "# Pump\n\nTurn it.", "{f}");
    }
}

/// The built `flynnos-preview` worker, if the workspace built it (it sits
/// beside the test's `deps` directory).
fn built_worker() -> Option<flynnos_preview::Worker> {
    let exe = std::env::current_exe().ok()?;
    let w = exe.parent()?.parent()?.join("flynnos-preview");
    if !cfg!(target_os = "linux") || !w.is_file() {
        return None;
    }
    let mut w = flynnos_preview::Worker::new(w, flynnos_preview::Limits::default());
    if let Some(l) = std::env::var_os("FLYNNOS_PDFIUM_LIB") {
        let l = PathBuf::from(l);
        w.pdfium_id = flynnos_preview::viewer::pdfium_id(&l);
        w.pdfium = Some(l);
    }
    Some(w)
}

/// An image's page picture through `resources/read` of a `flynn://view`
/// URI: a PNG from the jailed worker, only for recorded blobs, with read.
#[test]
fn a_page_picture_is_read_as_a_resource() {
    use flynnos_mcp::blobs::ReadErr;
    let Some(w) = built_worker() else {
        eprintln!("no built flynnos-preview worker on this OS: skipped");
        return;
    };
    let mut t = t_with("viewpng", true);
    t.core.viewer = Some(Arc::new(flynnos_preview::viewer::Viewer::new(
        Some(w),
        t.dir.join("previews"),
    )));
    t.seed();
    let blob = upload_png(&t, "key-up-000140")["data"]["blobs"][0]["blob"]
        .as_str()
        .unwrap()
        .to_owned();
    let hex = blob.trim_start_matches("blob:sha256:").to_owned();
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":blob,"filename":"dot.png"}]),
        "key-att-000140",
    );
    let f = view(&t, &format!("@view/sha256:{hex}"));
    assert_eq!(f["format"], "image");
    assert_eq!(f["pages"], 1);
    let uri = f["page"].as_str().unwrap().to_owned();
    assert_eq!(uri, format!("flynn://view/sha256:{hex}/page/1?width=1024"));
    let (mime, png) = t.core.read_view_page(&uri, &who()).unwrap();
    assert_eq!(mime, "image/png");
    assert!(png.starts_with(b"\x89PNG"));
    // page 2 of an image, an unknown blob, no read scope
    assert!(matches!(
        t.core
            .read_view_page(&format!("flynn://view/sha256:{hex}/page/2"), &who()),
        Err(ReadErr::Unavailable(_))
    ));
    assert_eq!(
        t.core.read_view_page(
            &format!("flynn://view/sha256:{}/page/1", "0".repeat(64)),
            &who()
        ),
        Err(ReadErr::NotFound)
    );
    assert_eq!(
        t.core
            .read_view_page(&uri, &with_scopes(flynnos_auth::ScopeSet::new())),
        Err(ReadErr::NotPermitted)
    );
}

/// One get reads at most three @view ids (each may start a worker); the
/// rest answer busy. revise replaces text with text only (phase 1).
#[test]
fn view_reads_are_capped_and_revise_keeps_the_kind() {
    let t = t_with("viewcap", true);
    t.seed();
    let mut ids = Vec::new();
    for n in 0..4 {
        let (b, _) = attach_text(
            &t,
            "FT-1",
            &format!("n{n}.md"),
            &format!("note {n}\n"),
            10 + n,
        );
        ids.push(format!(
            "@view/sha256:{}",
            b.trim_start_matches("blob:sha256:")
        ));
    }
    let g = t.ok("get", json!({"ids": ids}));
    let items = g["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "{g}");
    assert_eq!(
        items.iter().filter(|i| i["fields"]["busy"] == true).count(),
        1,
        "{g}"
    );
    assert!(
        items[3]["fields"]["reason"]
            .as_str()
            .unwrap()
            .contains("ask again")
    );
    // a picture cannot replace a note
    let (old, lk) = attach_text(&t, "FT-2", "a.md", "x\n", 20);
    let png = upload_png(&t, "key-up-000150")["data"]["blobs"][0]["blob"].clone();
    let p = t.plan_err(json!([{"op":"revise","link":lk,"from":old,"blob":png}]));
    assert_eq!(p["code"], "invalid_argument", "{p}");
    assert!(
        p["message"].as_str().unwrap().contains("text with text"),
        "{p}"
    );
}

/// A preview source standing in for flynnosd's (cache + preview service).
#[derive(Default)]
struct FakePreviews {
    asked: std::sync::Mutex<Vec<(String, String)>>,
    ready: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

impl flynnos_mcp::blobs::PreviewSource for FakePreviews {
    fn cached(&self, hash: &str, _mime: &str, full: bool) -> Option<Value> {
        self.ready.lock().unwrap().contains(hash).then(|| {
            let mut v = json!({"state": "ready", "kind": "image", "width": 1, "height": 1});
            if full {
                v["png"] = json!("iVBOR");
            }
            v
        })
    }
    fn request(&self, hash: &str, mime: &str) {
        self.asked.lock().unwrap().push((hash.into(), mime.into()));
    }
}

#[test]
fn upload_asks_for_previews_and_get_shows_them() {
    let fake = Arc::new(FakePreviews::default());
    let t = t_full("previews", true, Some(fake.clone()));
    t.seed();
    let r = upload_png(&t, "key-up-000150");
    let blob = r["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    let hash = blob.trim_start_matches("blob:sha256:").to_owned();
    // ingest: the upload asked for its preview
    assert_eq!(
        fake.asked.lock().unwrap().as_slice(),
        &[(hash.clone(), "image/png".to_owned())]
    );
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":blob,"filename":"a.png"}]),
        "key-att-000150",
    );
    // not ready yet: pending, and asked again
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    assert_eq!(
        g["items"][0]["attachments"][0]["preview"]["state"],
        "pending"
    );
    assert_eq!(fake.asked.lock().unwrap().len(), 2);
    // ready: the summary, never the base64 thumbnail, not even in view full
    // (FT-649); the row names the file and its viewer instead
    fake.ready.lock().unwrap().insert(hash);
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    let p = &g["items"][0]["attachments"][0]["preview"];
    assert_eq!(p["state"], "ready");
    assert!(p.get("png").is_none());
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "full"}));
    let a = &g["items"][0]["attachments"][0];
    assert_eq!(a["preview"]["state"], "ready");
    assert!(a["preview"].get("png").is_none(), "{a}");
    assert!(!g.to_string().contains("iVBOR"));
    assert!(a["blob"].is_string());
    assert!(
        a.get("resource_link").is_none() && a.get("view").is_none(),
        "{a}"
    );
    // without a source there is no preview field
    let t2 = t_with("nopreviews", true);
    t2.seed();
    let b2 = upload_png(&t2, "key-up-000151")["data"]["blobs"][0]["blob"].clone();
    t2.apply(
        json!([{"op":"attach","id":"FT-1","blob":b2,"filename":"a.png"}]),
        "key-att-000151",
    );
    let g = t2.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    assert!(g["items"][0]["attachments"][0].get("preview").is_none());
}

/// FT-600: a filename that was sent but is not a plain name is named and
/// explained, with its last part suggested; only a missing one is "required".
#[test]
fn a_bad_base64_filename_is_explained_not_called_missing() {
    let t = t_with("badname", true);
    let up = |files: Value, key: &str| {
        let (sc, err, _) = t.call("upload", json!({"files": files, "idempotency_key": key}));
        assert!(err, "{sc}");
        assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
        json!({"path": sc["mws"]["argument"], "message": sc["error"]["message"]})
    };
    let p = up(
        json!([{"base64": PNG_1X1, "filename": "../dir/qa-note.txt"}]),
        "key-up-000160",
    );
    assert_eq!(p["path"], "/files/0/filename");
    let m = p["message"].as_str().unwrap();
    assert!(!m.contains("required"), "{m}");
    assert!(m.contains("\"../dir/qa-note.txt\""), "{m}");
    assert!(m.contains("send just \"qa-note.txt\""), "{m}");
    let p = up(json!([{"base64": PNG_1X1}]), "key-up-000161");
    assert_eq!(p["path"], "/files/0/filename");
    assert!(p["message"].as_str().unwrap().contains("required"), "{p}");
    let p = up(
        json!([{"base64": PNG_1X1, "filename": ".."}]),
        "key-up-000162",
    );
    let m = p["message"].as_str().unwrap();
    assert!(!m.contains("required") && m.contains("not usable"), "{m}");
}

/// FT-601: an empty file (base64 "" or a 0-byte file by path) is refused,
/// and nothing is recorded.
#[test]
fn an_empty_file_is_refused_not_stored() {
    let t = t_with("empty", true);
    let (sc, err, _) = t.call(
        "upload",
        json!({"files": [{"base64": "", "filename": "empty.txt"}], "idempotency_key": "key-up-000170"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    assert_eq!(sc["mws"]["argument"], "/files/0/base64", "{sc}");
    assert!(
        sc["error"]["message"].as_str().unwrap().contains("empty"),
        "{sc}"
    );
    let zero = t.dir.join("root").join("zero.txt");
    std::fs::write(&zero, b"").unwrap();
    let (sc, err) = up_path(&t, &zero, "key-up-000171");
    assert!(err, "{sc}");
    assert_eq!(sc["mws"]["argument"], "/files/0/path", "{sc}");
    assert!(
        sc["error"]["message"].as_str().unwrap().contains("empty"),
        "{sc}"
    );
    assert_eq!(t.core.store.read(|v, _| v.blobs.len()), 0);
}

/// FT-650: `@view/` takes the blob id as upload and attachments name it,
/// every attachment row carries its ready-made `view` id, and a malformed
/// `@view` id says what the form is instead of pointing at find.
#[test]
fn view_takes_the_blob_id_and_rows_carry_their_view_id() {
    let t = t_with("viewid", true);
    t.seed();
    let (blob, _) = attach_text(&t, "FT-1", "notes.md", "# Hello\n", 20);
    let hex = blob.trim_start_matches("blob:sha256:").to_owned();
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    // FT-1050: the row's blob id is the viewer id too
    let row_blob = g["items"][0]["attachments"][0]["blob"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(row_blob, blob);
    let row_view = format!("@view/sha256:{hex}");
    for id in [
        row_view.clone(),
        format!("@view/{blob}"),
        format!("@view/flynn://blob/sha256:{hex}"),
        format!("@view/sha256:{}", hex.to_ascii_uppercase()),
    ] {
        let f = view(&t, &id);
        assert_eq!(f["blob"], blob.as_str(), "{id}");
        assert_eq!(f["text"], "# Hello\n", "{id}");
    }
    let g = t.ok(
        "get",
        json!({"ids": [format!("@view/sha256:{}", &hex[..12])]}),
    );
    let reason = g["items"][0]["fields"]["view"]["reason"].as_str().unwrap();
    assert!(reason.contains("@view/sha256:<64 hex>"), "{g}");
}

/// FT-603: attach with no filename takes the name the blob was uploaded
/// under; a blob no upload named gets one problem at filename, not two.
#[test]
fn attach_defaults_the_filename_to_the_upload_name() {
    let t = t_with("named", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000603")["data"]["blobs"][0]["blob"].clone();
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":blob}]),
        "key-att-000603",
    );
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    assert_eq!(
        g["items"][0]["attachments"][0]["filename"], "dot.jpg",
        "{g}"
    );
    // a name given on the attach still wins
    t.apply(
        json!([{"op":"attach","id":"FT-2","blob":blob,"filename":"panel.jpg"}]),
        "key-att-000604",
    );
    let g = t.ok("get", json!({"ids": ["FT-2"], "view": "work"}));
    assert_eq!(
        g["items"][0]["attachments"][0]["filename"], "panel.jpg",
        "{g}"
    );
    // no upload named this blob: one problem, at filename
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops": [{"op":"attach","id":"FT-1","blob":format!("blob:sha256:{}", "0".repeat(64))}]}),
    );
    assert!(err, "{sc}");
    let at: Vec<&Value> = sc["error"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["path"] == "/ops/0/filename")
        .collect();
    assert_eq!(at.len(), 1, "{sc}");
}

/// FT-1051: a small byte budget cuts the text, never the blob id or the
/// file name (cut short they look real and open nothing).
#[test]
fn a_small_view_read_never_cuts_ids_or_names() {
    let t = t_with("viewids", true);
    t.seed();
    let long: String = (0..400)
        .map(|i| format!("line {i} of the note\n"))
        .collect();
    let name = format!("{}.md", "a-rather-long-file-name-for-the-note".repeat(2));
    let (blob, _) = attach_text(&t, "FT-1", &name, &long, 60);
    let hex = blob.trim_start_matches("blob:sha256:");
    let g = t.ok(
        "get",
        json!({"ids": [format!("@view/sha256:{hex}")], "max_bytes": 1500}),
    );
    let f = &g["items"][0]["fields"];
    assert_eq!(f["blob"], blob.as_str(), "{g}");
    assert_eq!(f["filename"], name.as_str(), "{g}");
    assert!(f["text"].as_str().unwrap().len() < long.len(), "{g}");
}

/// FT-1057: void with unlink:true takes the item's attachment links too, so
/// none is left dangling; the file stays stored.
#[test]
fn void_with_unlink_takes_attachment_links_too() {
    let t = t_with("void-unlink", true);
    t.seed();
    let blob = upload_png(&t, "key-vu-000001")["data"]["blobs"][0]["blob"]
        .as_str()
        .unwrap()
        .to_owned();
    let hash = blob.trim_start_matches("blob:sha256:").to_owned();
    t.apply(
        json!([{"op":"attach","id":"FT-3","blob":blob,"filename":"log.txt"}]),
        "key-vu-000002",
    );
    let v = t.ok("get", json!({"ids": ["FT-3"]}))["items"][0]["v"].clone();
    t.apply(
        json!([{"op":"void","id":"FT-3","expected_version":v,"unlink":true,"reason":"test"}]),
        "key-vu-000003",
    );
    let (links, stored) = t
        .core
        .store
        .read(|v, _| (v.blob_attachments(&hash).len(), v.blobs.contains_key(&hash)));
    assert_eq!((links, stored), (0, true));
}

/// FT-893: attach adds one file link and edits nothing, so apply takes it
/// without a plan; a version guard on it still needs a plan.
#[test]
fn an_attach_applies_inline_without_a_plan() {
    let t = t_with("inline", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000070")["data"]["blobs"][0]["blob"].clone();
    let r = t.ok(
        "apply",
        json!({"ops":[{"op":"attach","id":"FT-3","blob":blob,"filename":"a.png"}],
               "idempotency_key":"key-att-000070"}),
    );
    assert_eq!(r["mws"]["outcome"], "applied", "{r}");
    let g = t.ok("get", json!({"ids": ["FT-3"], "view": "full"}));
    assert_eq!(g["items"][0]["attachments"][0]["filename"], "a.png", "{g}");
    // with an expected_version it is a guarded write: plan first
    let (e, err, _) = t.call(
        "apply",
        json!({"ops":[{"op":"attach","id":"FT-3","blob":blob,"filename":"b.png","expected_version":"v:1"}],
               "idempotency_key":"key-att-000071"}),
    );
    assert!(err, "{e}");
}

/// FT-1063: a link a batch removed is named in `links_removed`, not only
/// listed beside the ones it added.
#[test]
fn a_detach_answer_names_the_removed_link() {
    let t = t_with("gone", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000080")["data"]["blobs"][0]["blob"].clone();
    let a = t.apply(
        json!([{"op":"attach","id":"FT-3","blob":blob,"filename":"a.png"}]),
        "key-att-000080",
    );
    assert!(a["data"].get("links_removed").is_none(), "{a}");
    let lk =
        t.ok("get", json!({"ids": ["FT-3"], "view": "work"}))["items"][0]["attachments"][0]["lk"]
            .as_str()
            .unwrap()
            .to_owned();
    let d = t.apply(json!([{"op":"detach","link":lk}]), "key-det-000080");
    assert_eq!(d["data"]["links_removed"], json!([lk]), "{d}");
    // FT-1063: the removed link is in links_removed only, not in links
    assert!(
        d["data"].get("links").is_none() && d["data"].get("links_added").is_none(),
        "{d}"
    );
}

/// FT-1063: a batch that adds one link and removes another lists each once.
#[test]
fn links_lists_only_what_was_added() {
    let t = t_with("addgone", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000081")["data"]["blobs"][0]["blob"].clone();
    t.apply(
        json!([{"op":"attach","id":"FT-3","blob":blob,"filename":"a.png"}]),
        "key-att-000081",
    );
    let lk =
        t.ok("get", json!({"ids": ["FT-3"], "view": "work"}))["items"][0]["attachments"][0]["lk"]
            .as_str()
            .unwrap()
            .to_owned();
    let second = t.ok(
        "upload",
        json!({"files": [{"text": "second file", "filename": "b.txt"}], "idempotency_key": "key-up-000082"}),
    )["data"]["blobs"][0]["blob"]
        .clone();
    let p = t.ok(
        "plan",
        json!({"ops":[
            {"op":"attach","id":"FT-3","blob":second,"filename":"b.txt"},
            {"op":"detach","link":lk}]}),
    );
    let d = t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-att-000082"}),
    );
    assert_eq!(d["data"]["links_removed"], json!([lk]), "{d}");
    let added = d["data"]["links_added"].as_array().unwrap();
    assert_eq!(added.len(), 1, "{d}");
    assert_eq!(d["data"]["links"], d["data"]["links_added"], "{d}");
    assert_ne!(added[0], json!(lk), "{d}");
}

fn upload_text(t: &T, name: &str, text: &str, key: &str) -> String {
    t.ok(
        "upload",
        json!({"files": [{"text": text, "filename": name}], "idempotency_key": key}),
    )["data"]["blobs"][0]["blob"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// FT-1005: an upload is an entry of the history feed, and a file's own
/// history says who sent it and where it was attached and detached.
#[test]
fn an_upload_is_in_the_feed_and_a_file_has_its_own_history() {
    let t = t_with("b6hist", true);
    t.seed();
    let blob = upload_text(&t, "notes.txt", "alpha", "key-b6h-00001");
    let feed = t.ok("history", json!({"limit": 50}));
    let rows = feed["entries"].as_array().unwrap();
    let up = rows
        .iter()
        .find(|r| r["op"] == "upload")
        .unwrap_or_else(|| panic!("no upload row: {feed}"));
    assert_eq!(up["blob"], json!(blob), "{up}");
    assert_eq!(up["agent"], "a", "{up}");
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":blob,"filename":"notes.txt"}]),
        "key-b6h-00002",
    );
    let h = t.ok("history", json!({"id": blob}));
    let ops: Vec<&str> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["op"].as_str())
        .collect();
    assert_eq!(ops, ["upload", "attach"], "{h}");
    assert_eq!(h["entries"][1]["filename"], "notes.txt", "{h}");
    // a hash nobody uploaded is not found, not "not an item id"
    let (sc, err, _) = t.call(
        "history",
        json!({"id": format!("blob:sha256:{}", "0".repeat(64))}),
    );
    assert!(err, "{sc}");
}

/// FT-1005: a second, different file of the same name on a ticket warns;
/// an op that was already true does not count in applied_count.
#[test]
fn same_names_warn_and_no_change_ops_are_not_counted() {
    let t = t_with("b6same", true);
    t.seed();
    let one = upload_text(&t, "n.txt", "alpha", "key-b6s-00001");
    let two = upload_text(&t, "n2.txt", "beta", "key-b6s-00002");
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":one,"filename":"notes.txt"}]),
        "key-b6s-00003",
    );
    let p = t.ok(
        "plan",
        json!({"ops": [{"op":"attach","id":"FT-1","blob":two,"filename":"notes.txt"}]}),
    );
    assert!(p.to_string().contains("same_filename"), "{p}");
    // the same attach again is already true; the other one is a change
    let p = t.ok(
        "plan",
        json!({"ops": [
            {"op":"attach","id":"FT-1","blob":one,"filename":"notes.txt"},
            {"op":"attach","id":"FT-1","blob":two,"filename":"other.txt"}
        ]}),
    );
    let a = t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-b6s-00004"}),
    );
    assert_eq!(a["mws"]["applied_count"], 1, "{a}");
}

/// FT-783: the attach preview shows the name the file will carry.
#[test]
fn the_attach_preview_shows_the_filename() {
    let t = t_with("b6name", true);
    t.seed();
    let blob = upload_text(&t, "first.txt", "alpha", "key-b6n-00001");
    let p = t.ok(
        "plan",
        json!({"ops": [{"op":"attach","id":"FT-1","blob":blob}]}),
    );
    assert!(p.to_string().contains("first.txt"), "{p}");
}

/// FT-1005: for a file the plan's order counts: an item closed earlier in
/// the same plan takes no attachment.
#[test]
fn a_file_is_not_attached_to_an_item_closed_earlier_in_the_plan() {
    let t = t_with("b6close", true);
    t.seed();
    let blob = upload_text(&t, "a.txt", "alpha", "key-b6c-00001");
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops": [
            {"op":"close","id":"FT-3","expected_version":"v:1"},
            {"op":"attach","id":"FT-3","blob":blob,"filename":"a.txt"}
        ]}),
    );
    assert!(err, "{sc}");
}

/// FT-995: the attach row says attach, with the file name, and is not
/// marked unverified for a blob that exists; detach takes the item and the
/// file (blob id or file name) the way attach names them.
#[test]
fn attach_previews_as_attach_and_detach_takes_the_item_and_the_file() {
    let t = t_with("detfile", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000090")["data"]["blobs"][0]["blob"].clone();
    let p = t.ok(
        "plan",
        json!({"ops":[{"op":"attach","id":"FT-3","blob":blob,"filename":"a.png"}]}),
    );
    let row = &p["preview"][0];
    assert_eq!(row["op"], "attach", "{p}");
    assert_eq!(row["filename"], "a.png", "{p}");
    assert!(row.get("unverified").is_none(), "{p}");
    t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-att-000090"}),
    );
    // detach by item and blob
    let p = t.ok(
        "plan",
        json!({"ops":[{"op":"detach","id":"FT-3","blob":blob}]}),
    );
    assert_eq!(p["preview"][0]["op"], "detach", "{p}");
    t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-det-000090"}),
    );
    let g = t.ok("get", json!({"ids": ["FT-3"], "view": "work"}));
    assert!(
        g["items"][0]["attachments"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{g}"
    );
    // detach by item and file name, after attaching again
    t.apply(
        json!([{"op":"attach","id":"FT-3","blob":blob,"filename":"b.png"}]),
        "key-att-000091",
    );
    let d = t.apply(
        json!([{"op":"detach","id":"FT-3","filename":"b.png"}]),
        "key-det-000091",
    );
    assert_eq!(
        d["data"]["links_removed"].as_array().unwrap().len(),
        1,
        "{d}"
    );
    // a file the item does not hold is one clear problem
    let p = t.plan_err(json!([{"op":"detach","id":"FT-3","filename":"nope.png"}]));
    assert_eq!(p["code"], "not_found", "{p}");
    assert_eq!(p["path"], "/ops/0/id", "{p}");
}

/// FT-1064: a link of type attachment to a blob takes the upload name.
#[test]
fn a_link_to_a_blob_takes_the_upload_name() {
    let t = t_with("linkname", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000092")["data"]["blobs"][0]["blob"].clone();
    t.apply(
        json!([{"op":"link","from":"FT-3","type":"attachment","to":blob}]),
        "key-lnk-000092",
    );
    let g = t.ok("get", json!({"ids": ["FT-3"], "view": "work"}));
    assert_eq!(
        g["items"][0]["attachments"][0]["filename"], "dot.jpg",
        "{g}"
    );
}

/// FT-1063: a write that creates and attaches lists the item that got the
/// file; release_after names the release receipt.
#[test]
fn an_attach_beside_a_create_lists_the_item_that_got_the_file() {
    let t = t_with("filesitem", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000093")["data"]["blobs"][0]["blob"].clone();
    let r = t.apply(
        json!([
            {"op":"create","kind":"task","fields":{"title":"new one"}},
            {"op":"attach","id":"FT-3","blob":blob,"filename":"a.png"}
        ]),
        "key-att-000093",
    );
    let ids: Vec<&str> = r["mws"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert!(ids.contains(&"FT-3"), "{r}");
    assert!(ids.len() >= 2, "{r}");
}

/// FT-893: an inline refusal that sends the batch to plan keeps the claim
/// the apply carried.
#[test]
fn the_plan_hint_after_an_inline_refusal_keeps_the_claim() {
    let t = t_with("hintclaim", true);
    t.seed();
    let (e, err, _) = t.call(
        "apply",
        json!({"ops":[{"op":"close","id":"FT-3","expected_version":"v:1","resolution":"done"},
                      {"op":"close","id":"FT-2","expected_version":"v:1","resolution":"done"}],
               "claim":{"id":"cl-1","token":"x"},
               "idempotency_key":"key-hint-000094"}),
    );
    assert!(err, "{e}");
    let next = &e["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan", "{e}");
    assert_eq!(next["args"]["claim"]["id"], "cl-1", "{e}");
}

/// FT-1078: an inline update that changes the kind says that is why it
/// needs a plan.
#[test]
fn an_inline_kind_change_says_the_kind_change_needs_a_plan() {
    let t = t_with("kindinline", true);
    t.seed();
    let (e, err, _) = t.call(
        "apply",
        json!({"ops":[{"op":"update","id":"FT-3","expected_version":"v:1","set":{"kind":"bug"}}],
               "idempotency_key":"key-kind-000095"}),
    );
    assert!(err, "{e}");
    let m = e["error"]["problems"][0]["message"].as_str().unwrap();
    assert!(m.contains("kind change needs a plan"), "{m}");
}

/// FT-995: the same words twice on one item in one comment batch are both
/// written, with a warning naming the repeat; each comment id has its item.
#[test]
fn a_repeated_comment_in_one_batch_warns_and_pairs_ids_with_items() {
    let t = t_with("dupcm", true);
    t.seed();
    let r = t.ok(
        "comment",
        json!({"comments":[
            {"id":"FT-1","body":"same words"},
            {"id":"FT-2","body":"other"},
            {"id":"FT-1","body":"same words"}],
            "idempotency_key":"key-cm-000096"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 3, "{r}");
    assert_eq!(r["data"]["warnings"][0]["code"], "duplicate_comment", "{r}");
    assert_eq!(r["data"]["warnings"][0]["path"], "/comments/2", "{r}");
    assert_eq!(r["data"]["comment_items"][1]["item"], "FT-2", "{r}");
}

/// FT-971: the same unlink twice in one plan is one unlink and a warning,
/// and the row names the record it removes.
#[test]
fn a_repeated_unlink_warns_and_names_the_link() {
    let t = t_with("dupunlink", true);
    t.seed();
    let p = t.ok(
        "plan",
        json!({"ops":[
            {"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"},
            {"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"}]}),
    );
    assert_eq!(p["warnings"][0]["code"], "duplicate_op", "{p}");
    assert_eq!(p["warnings"][0]["path"], "/ops/1", "{p}");
    assert!(
        p["preview"][0]["link"].as_str().unwrap().starts_with("LK-"),
        "{p}"
    );
}

/// FT-783: the default filename is the first name this caller uploaded the
/// blob under; another caller's upload name is never borrowed.
#[test]
fn the_default_filename_is_the_first_own_upload_name_and_never_anothers() {
    let t = t_with("ownname", true);
    t.seed();
    let up = |name: &str, key: &str, w: &Ident| {
        let (sc, err, _) = t.call_as(
            "upload",
            json!({"files": [{"base64": PNG_1X1, "filename": name}], "idempotency_key": key}),
            w,
        );
        assert!(!err, "{sc}");
        sc["data"]["blobs"][0]["blob"].clone()
    };
    // the same caller uploads the same bytes twice: the first name wins
    let blob = up("first.jpg", "key-up-000783a", &who());
    up("second.jpg", "key-up-000783b", &who());
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":blob}]),
        "key-att-000783",
    );
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    assert_eq!(
        g["items"][0]["attachments"][0]["filename"], "first.jpg",
        "{g}"
    );
    // another caller attaching bytes only the first one uploaded gets no
    // default name from that upload
    let (sc, err, _) = t.call_as(
        "plan",
        json!({"ops": [{"op":"attach","id":"FT-2","blob":blob}]}),
        &remote(),
    );
    assert!(err, "{sc}");
    let at: Vec<&Value> = sc["error"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["path"] == "/ops/0/filename")
        .collect();
    assert_eq!(at.len(), 1, "{sc}");
}

/// FT-1078: a NUL in an upload path is named, whether or not the path is
/// under an upload root, never "must be absolute".
#[test]
fn a_nul_in_an_upload_path_is_named() {
    let t = t_with("nulpath", true);
    let inside = format!("{}/root/a\u{0}b.txt", t.dir.display());
    for (i, p) in ["/home/claude/files/DV-7/\u{0}x".to_owned(), inside]
        .into_iter()
        .enumerate()
    {
        let (sc, err, _) = t.call(
            "upload",
            json!({"files": [{"path": p}], "idempotency_key": format!("key-up-00019{i}")}),
        );
        assert!(err, "{sc}");
        let text = sc.to_string();
        assert!(text.contains("NUL byte"), "{text}");
        assert!(!text.contains("must be absolute"), "{text}");
    }
}

/// FT-1063: a write that only attaches files to existing items still lists
/// those items in mws.items.
#[test]
fn an_attach_alone_lists_the_item_that_got_the_file() {
    let t = t_with("attachonly", true);
    t.seed();
    let blob = upload_png(&t, "key-up-000095")["data"]["blobs"][0]["blob"].clone();
    let r = t.apply(
        json!([
            {"op":"attach","id":"FT-3","blob":blob,"filename":"a.png"},
            {"op":"attach","id":"FT-2","blob":blob,"filename":"b.png"}
        ]),
        "key-att-000095",
    );
    let ids: Vec<&str> = r["mws"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert!(ids.contains(&"FT-3") && ids.contains(&"FT-2"), "{r}");
}

/// FT-1005 (live check): the upload entry in the history feed carries the
/// filename and size; the same bytes sent again under a new name leave their
/// own entry; item history rows say attach, detach or revise as their op.
#[test]
fn the_feed_names_each_upload_and_item_rows_use_attach_and_detach() {
    let t = t_with("feed-names", true);
    t.seed();
    let first = upload_png(&t, "key-feed-000001");
    let blob = first["data"]["blobs"][0]["blob"]
        .as_str()
        .unwrap()
        .to_owned();
    let again = t.ok(
        "upload",
        json!({"files": [{"base64": PNG_1X1, "filename": "renamed.png"}], "idempotency_key": "key-feed-000002"}),
    );
    assert_eq!(again["data"]["blobs"][0]["existed"], true, "{again}");
    let feed = t.ok("history", json!({"since": "m:0", "limit": 50}));
    let ups: Vec<&Value> = feed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["op"] == "upload")
        .collect();
    assert_eq!(ups.len(), 2, "{feed}");
    assert_eq!(ups[0]["filename"], "dot.jpg", "{feed}");
    assert!(ups[0]["size"].as_u64().unwrap() > 0, "{feed}");
    assert_eq!(ups[0]["blob"], json!(blob), "{feed}");
    assert_eq!(ups[1]["filename"], "renamed.png", "{feed}");
    assert_eq!(ups[1]["reupload"], true, "{feed}");
    assert!(ups[1]["size"].as_u64().unwrap() > 0, "{feed}");
    // one file's own history: both uploads
    let h = t.ok("history", json!({"id": blob}));
    let n = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["op"] == "upload")
        .count();
    assert_eq!(n, 2, "{h}");
    // attach then detach: the item's rows use those names as their op
    t.apply(
        json!([{"op":"attach","id":"FT-1","blob":blob,"filename":"dot.jpg"}]),
        "key-feed-000003",
    );
    let lk =
        t.ok("get", json!({"ids": ["FT-1"], "view": "work"}))["items"][0]["attachments"][0]["lk"]
            .as_str()
            .unwrap()
            .to_owned();
    t.apply(json!([{"op":"detach","link":lk}]), "key-feed-000004");
    let h = t.ok("history", json!({"id": "FT-1", "limit": 20}));
    let ops: Vec<&str> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["link"]["type"] == "attachment")
        .map(|e| e["op"].as_str().unwrap())
        .collect();
    assert!(ops.contains(&"attach") && ops.contains(&"detach"), "{h}");
    assert!(!ops.contains(&"link") && !ops.contains(&"unlink"), "{h}");
}
