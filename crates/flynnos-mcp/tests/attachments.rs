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
        scopes: None,
    }
}

fn remote() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-x".into(),
            session: "r".into(),
        }),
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
    // ready: the summary, the thumbnail only in view full
    fake.ready.lock().unwrap().insert(hash);
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}));
    let p = &g["items"][0]["attachments"][0]["preview"];
    assert_eq!(p["state"], "ready");
    assert!(p.get("png").is_none());
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "full"}));
    assert!(g["items"][0]["attachments"][0]["preview"]["png"].is_string());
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
