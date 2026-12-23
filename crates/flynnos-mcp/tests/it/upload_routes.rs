//! FT-790: documents reach tickets without the model retyping them. `upload`
//! takes `{text, filename}`, and on the service `{path}` under ARCADE's
//! files folder, read on ARCADE by `files.py`; `device_copy` with
//! `store_blob` stores what landed; every refusal names the route that works
//! for the connection. ARCADE here is a made-up one: its `files.py` runs on
//! this machine with a home folder in a temp folder. Synthetic data only.

#![cfg(unix)]

use crate::common;
use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::Uploads;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// ARCADE: runs `files.py` here, with `home` as every login's home folder;
/// a job (device_copy) gets `job` as its answer.
struct Fake {
    home: PathBuf,
    job: Mutex<String>,
    asked: Mutex<usize>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let last = args.last().unwrap();
        if !last.starts_with("sudo -n python3 -I -c ") {
            return Ok(Raw {
                status: 0,
                stdout: self.job.lock().unwrap().clone().into_bytes(),
                stderr: String::new(),
            });
        }
        *self.asked.lock().unwrap() += 1;
        let n: usize = last.rsplit(' ').next().unwrap().parse().unwrap();
        let program = std::str::from_utf8(&stdin[..n]).unwrap();
        assert!(program.contains("O_NOFOLLOW"), "files.py went along");
        let prelude = format!(
            "import pwd\nclass P: pw_dir = {:?}\npwd.getpwnam = lambda n: P\n",
            self.home.display().to_string()
        );
        let mut c = Command::new("python3")
            .args(["-I", "-c", &format!("{prelude}{program}")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(&stdin[n..]).unwrap();
        let o = c.wait_with_output().unwrap();
        Ok(Raw {
            status: o.status.code().unwrap_or(-1),
            stdout: o.stdout,
            stderr: String::new(),
        })
    }
}

struct Rig {
    core: Core<MemStore>,
    fake: Arc<Fake>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A rig with ARCADE on the list (`arcade`, DV-1) and a device `bench`
/// (DV-2); `reach: false` is a server that cannot reach devices.
fn rig(tag: &str, reach: bool) -> Rig {
    rig_roots(tag, reach, false)
}

/// As [`rig`], with `roots`: an upload root `root` in the rig's folder.
fn rig_roots(tag: &str, reach: bool, roots: bool) -> Rig {
    let dir = std::env::temp_dir().join(format!("fmup-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home/files/DV-2")).unwrap();
    std::fs::create_dir_all(dir.join("ssh/known")).unwrap();
    // the real path: macOS's temp folder is behind a link
    let dir = std::fs::canonicalize(&dir).unwrap();
    let roots = if roots {
        std::fs::create_dir_all(dir.join("root")).unwrap();
        vec![dir.join("root")]
    } else {
        vec![]
    };
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let fake = Arc::new(Fake {
        home: dir.join("home"),
        job: Mutex::new(String::new()),
        asked: Mutex::new(0),
    });
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_uploads(
        Uploads::new(
            dir.join("blobs"),
            &roots,
            None,
            flynnos_mcp::blobs::DEFAULT_QUOTA,
        )
        .unwrap(),
    );
    let core = if reach {
        let r = Reach::with_carry(&dir.join("ssh"), fake.clone());
        core.with_reach(Some(Arc::new(r)))
    } else {
        core
    };
    let r = Rig { core, fake, dir };
    if reach {
        for (name, addr) in [("arcade", "localhost"), ("bench", "bench.example")] {
            r.write(
                json!({"op": "create", "kind": "device", "fields": {"name": name,
                    "system": "Synthetic Linux", "addresses": [addr]}}),
                &format!("k-create-{name}"),
            );
            r.ok("device", json!({"do": "accept", "device": name}));
        }
    }
    r
}

fn remote(scopes: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        door: flynnos_sextant::Door::Remote,
        scopes: Some(ScopeSet::parse(scopes).unwrap()),
    }
}

const SHELL: &str = "flynnos:read flynnos:write devices:read devices:shell";

impl Rig {
    fn call_as(&self, who: &Ident, name: &str, args: Value) -> (Value, bool) {
        let r = self.core.call(name, args.as_object().cloned(), who);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (v, err) = self.call_as(&common::agent("desk-a"), name, args);
        assert!(!err, "{name}: {v}");
        v
    }
    fn write(&self, op: Value, key: &str) {
        let p = self.ok("plan", json!({"ops": [op]}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        );
    }
    fn files(&self) -> PathBuf {
        self.dir.join("home/files")
    }
    /// One `upload` of `file` as `who`: the answer, and whether it failed.
    fn up(&self, who: &Ident, file: Value, key: &str) -> (Value, bool) {
        self.call_as(
            who,
            "upload",
            json!({"files": [file], "idempotency_key": key}),
        )
    }
    fn bytes(&self, blob: &Value) -> Vec<u8> {
        let hex = blob.as_str().unwrap().trim_start_matches("blob:sha256:");
        self.core
            .read_blob(
                &format!("flynn://blob/sha256:{hex}"),
                &common::agent("desk-a"),
            )
            .unwrap()
            .1
    }
}

const DOC: &str = "# Synthetic design\n\nA plan with “quotes”, ünïcödé and a table:\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";

#[test]
fn text_upload_round_trips_and_keeps_the_byte_cap() {
    let r = rig("text", false);
    let who = remote("flynnos:read flynnos:write");
    let (v, err) = r.up(
        &who,
        json!({"text": DOC, "filename": "design.md"}),
        "k-text-0001",
    );
    assert!(!err, "{v}");
    let row = &v["data"]["blobs"][0];
    assert_eq!(row["filename"], "design.md");
    assert_eq!(row["size"], DOC.len());
    assert_eq!(r.bytes(&row["blob"]), DOC.as_bytes());
    // a name is needed, nothing empty is kept, and the cap is in bytes
    let (v, err) = r.up(&who, json!({"text": DOC}), "k-text-0002");
    assert!(
        err && v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("filename is required with text"),
        "{v}"
    );
    let (v, err) = r.up(&who, json!({"text": "", "filename": "e.md"}), "k-text-0003");
    assert!(
        err && v["error"]["message"].as_str().unwrap().contains("empty"),
        "{v}"
    );
    let big = "é".repeat(flynnos_mcp::blobs::MAX_INLINE / 2 + 1);
    let (v, err) = r.up(
        &who,
        json!({"text": big, "filename": "big.md"}),
        "k-text-0004",
    );
    assert!(err, "{v}");
    assert_eq!(v["mws"]["code"], "payload_too_large", "{v}");
    let (v, err) = r.up(
        &who,
        json!({"text": DOC, "base64": "aGk=", "filename": "x.md"}),
        "k-text-0005",
    );
    assert!(err && v["error"]["code"] == "invalid_argument", "{v}");
}

#[test]
fn a_path_in_arcades_files_folder_is_read_there_and_stored() {
    let r = rig("path", true);
    let f = r.files().join("DV-2/design-2026-12-15-175213.md");
    std::fs::write(&f, DOC).unwrap();
    let who = remote(SHELL);
    let (v, err) = r.up(&who, json!({"path": f}), "k-path-0001");
    assert!(!err, "{v}");
    let row = &v["data"]["blobs"][0];
    assert_eq!(row["filename"], "design-2026-12-15-175213.md");
    assert_eq!(r.bytes(&row["blob"]), DOC.as_bytes());
    // a name of its own
    let (v, err) = r.up(
        &who,
        json!({"path": f, "filename": "design.md"}),
        "k-path-0002",
    );
    assert!(!err, "{v}");
    assert_eq!(v["data"]["blobs"][0]["filename"], "design.md");
}

#[test]
fn nothing_outside_the_files_folder_is_read() {
    let r = rig("escape", true);
    let secret = r.dir.join("home/secret.txt");
    std::fs::write(&secret, "synthetic secret").unwrap();
    std::os::unix::fs::symlink(&secret, r.files().join("DV-2/link.md")).unwrap();
    std::os::unix::fs::symlink(r.dir.join("home"), r.files().join("up")).unwrap();
    std::fs::create_dir_all(r.files().join("DV-2/dir")).unwrap();
    let who = remote(SHELL);
    let files = r.files().display().to_string();
    for (i, p) in [
        format!("{files}/../secret.txt"),
        format!("{files}/DV-2/../../secret.txt"),
        format!("{files}/DV-2/link.md"),
        format!("{files}/up/secret.txt"),
        secret.display().to_string(),
        "/etc/passwd".into(),
    ]
    .iter()
    .enumerate()
    {
        let (v, err) = r.up(&who, json!({"path": p}), &format!("k-esc-{i:04}"));
        assert!(err, "{p}: {v}");
        assert_eq!(v["mws"]["code"], "not_permitted", "{p}: {v}");
        assert!(!v.to_string().contains("synthetic secret"), "{v}");
    }
    assert_eq!(r.core.store.read(|v, _| v.blobs.len()), 0, "nothing stored");
}

/// FT-804: inside the folder, a missing file is not_found, a folder is
/// invalid_argument, and a file over the limit is payload_too_large.
#[test]
fn a_file_in_the_folder_says_what_is_wrong_with_it() {
    let r = rig("kinds", true);
    std::fs::create_dir_all(r.files().join("DV-2/dir")).unwrap();
    // sparse: over the limit without writing it
    let big = std::fs::File::create(r.files().join("DV-2/big.bin")).unwrap();
    big.set_len(flynnos_devices::files::MAX_BYTES + 1).unwrap();
    let who = remote(SHELL);
    let files = r.files().display().to_string();
    for (i, (p, code)) in [
        (format!("{files}/DV-2/nothing.md"), "not_found"),
        (format!("{files}/DV-9/nothing.md"), "not_found"),
        (format!("{files}/DV-2/dir"), "invalid_argument"),
        (format!("{files}/DV-2/big.bin"), "payload_too_large"),
    ]
    .iter()
    .enumerate()
    {
        let (v, err) = r.up(&who, json!({"path": p}), &format!("k-kind-{i:04}"));
        assert!(err, "{p}: {v}");
        assert_eq!(v["mws"]["code"], *code, "{p}: {v}");
    }
    assert_eq!(r.core.store.read(|v, _| v.blobs.len()), 0, "nothing stored");
}

/// A files folder that is a link is not read through (FT-804).
#[test]
fn a_linked_files_folder_is_not_read() {
    let r = rig("linked", true);
    let real = r.dir.join("elsewhere");
    std::fs::rename(r.files(), &real).unwrap();
    std::fs::write(real.join("DV-2/notes.md"), DOC).unwrap();
    std::os::unix::fs::symlink(&real, r.files()).unwrap();
    let p = r.files().join("DV-2/notes.md");
    let (v, err) = r.up(&remote(SHELL), json!({"path": p}), "k-link-0001");
    assert!(err, "{v}");
    assert_eq!(v["mws"]["code"], "not_permitted", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("is a link"),
        "{v}"
    );
}

/// A local caller with upload roots whose path is outside them falls
/// through to ARCADE's files folder; there, the answer for a path outside
/// that folder is the same whether something is there or not.
#[test]
fn a_local_path_outside_the_roots_tells_nothing_on_arcade_either() {
    let r = rig_roots("local", true, true);
    std::fs::create_dir_all(r.dir.join("outside")).unwrap();
    std::fs::write(r.dir.join("outside/real.txt"), "synthetic").unwrap();
    let desk = common::agent("desk-a");
    let up = |p: PathBuf, key: &str| r.up(&desk, json!({"path": p}), key);
    let (a, ea) = up(r.dir.join("outside/real.txt"), "k-local-0001");
    let (b, eb) = up(r.dir.join("outside/none.txt"), "k-local-0002");
    assert!(ea && eb, "{a} {b}");
    assert_eq!(a["mws"]["code"], "not_permitted", "{a}");
    assert_eq!(a["error"]["message"], b["error"]["message"]);
    assert!(!a.to_string().contains("real.txt"), "{a}");
}

#[test]
fn refusals_name_the_route_that_works_here() {
    let msg = |v: &Value| v["error"]["message"].as_str().unwrap_or("").to_owned();
    // remote, no device reach: text or base64
    let r = rig("routes-a", false);
    let (v, err) = r.up(
        &remote("flynnos:read flynnos:write"),
        json!({"path": "/home/claude/files/DV-7/a.md"}),
        "k-route-0001",
    );
    assert!(err && v["mws"]["code"] == "not_permitted", "{v}");
    assert!(
        msg(&v).contains("{\"text\":\"...\",\"filename\":\"notes.md\"}"),
        "{v}"
    );
    // local, no upload roots: how to set one
    let (v, err) = r.up(
        &common::agent("desk-a"),
        json!({"path": "/tmp/a.md"}),
        "k-route-0002",
    );
    assert!(err && msg(&v).contains("--upload-root DIR"), "{v}");
    // the service, a connection without the shell permission
    let r = rig("routes-b", true);
    let (v, err) = r.up(
        &remote("flynnos:read flynnos:write devices:read"),
        json!({"path": "/home/claude/files/DV-2/a.md"}),
        "k-route-0003",
    );
    assert!(err && msg(&v).contains("devices:shell"), "{v}");
    assert!(msg(&v).contains("\"text\""), "{v}");
    assert_eq!(*r.fake.asked.lock().unwrap(), 0, "ARCADE was not asked");
    // with it, outside the folder: the folder, device_copy and text
    let (v, err) = r.up(
        &remote(SHELL),
        json!({"path": "/etc/passwd"}),
        "k-route-0004",
    );
    assert!(err, "{v}");
    let m = msg(&v);
    assert!(m.contains(&r.files().display().to_string()), "{m}");
    assert!(m.contains("device_copy") && m.contains("store_blob"), "{m}");
    assert!(m.contains("\"text\""), "{m}");
}

#[test]
fn device_copy_stores_what_landed_and_gives_the_attach_call() {
    let r = rig("copy", true);
    let at = r.files().join("DV-2/design-2026-12-15-175213.md");
    std::fs::write(&at, DOC).unwrap();
    let out = format!(
        "copied and checked: {} on ARCADE (file, {} bytes, sha256 0)\n",
        at.display(),
        DOC.len()
    );
    *r.fake.job.lock().unwrap() =
        format!("hydrap0id done 0 {} {} 0 0\n{out}", out.len(), out.len());
    let (v, err) = r.call_as(
        &remote(SHELL),
        "device_copy",
        json!({"device": "bench", "to": "arcade", "path": "/home/me/design.md",
            "why": "synthetic", "attach": "FT-12"}),
    );
    assert!(!err, "{v}");
    let row = &v["store_blob"];
    assert_eq!(row["stored"], true, "{v}");
    assert_eq!(
        row["blob"]["filename"], "design.md",
        "the device file's name"
    );
    assert_eq!(r.bytes(&row["blob"]["blob"]), DOC.as_bytes());
    let next = &v["next_call"];
    assert_eq!(next["tool"], "plan", "{v}");
    assert_eq!(next["arguments"]["ops"][0]["op"], "attach");
    assert_eq!(next["arguments"]["ops"][0]["id"], "FT-12");
    assert_eq!(next["arguments"]["ops"][0]["blob"], row["blob"]["blob"]);
    // only copies to ARCADE, and only into its files folder
    let (v, err) = r.call_as(
        &remote(SHELL),
        "device_copy",
        json!({"device": "bench", "to": "device", "path": "/x", "arcade_path": "/y",
            "why": "synthetic", "store_blob": true}),
    );
    assert!(err && v["error"]["code"] == "invalid_argument", "{v}");
    let (v, err) = r.call_as(
        &remote(SHELL),
        "device_copy",
        json!({"device": "bench", "to": "arcade", "path": "/x", "arcade_path": "/srv/x",
            "why": "synthetic", "store_blob": true}),
    );
    assert!(
        err && v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("files folder"),
        "{v}"
    );
}

/// store_blob stores nothing while the copy runs or when it failed, and
/// says what to do instead (FT-804).
#[test]
fn store_blob_waits_for_a_copy_that_runs_and_skips_one_that_failed() {
    let r = rig("copy-states", true);
    let copy = |key: &str| {
        let (v, err) = r.call_as(
            &remote(SHELL),
            "device_copy",
            json!({"device": "bench", "to": "arcade", "path": "/home/me/design.md",
                "why": key, "store_blob": true}),
        );
        assert!(!err, "{v}");
        v
    };
    *r.fake.job.lock().unwrap() = "hydrap0id running - 0 0 0 0\n".into();
    let v = copy("synthetic running");
    assert_eq!(v["state"], "running", "{v}");
    assert_eq!(v["store_blob"]["stored"], false, "{v}");
    assert!(
        v["store_blob"]["hint"]
            .as_str()
            .unwrap()
            .contains("still running"),
        "{v}"
    );
    let err = "the copy is not complete; nothing was kept\n";
    *r.fake.job.lock().unwrap() =
        format!("hydrap0id done 1 0 0 {} {}\n{err}", err.len(), err.len());
    let v = copy("synthetic failed");
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["store_blob"]["stored"], false, "{v}");
    assert!(
        v["store_blob"]["hint"]
            .as_str()
            .unwrap()
            .contains("did not finish"),
        "{v}"
    );
    assert_eq!(r.core.store.read(|v, _| v.blobs.len()), 0, "nothing stored");
}
