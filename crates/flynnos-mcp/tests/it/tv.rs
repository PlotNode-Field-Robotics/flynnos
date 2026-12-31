//! The `tv` tool (FT-756): which screen, what is sent to the program on
//! ARCADE, what is recorded and what is not, over a made-up ARCADE. The
//! program's own checks are in `flynnos-devices`. Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// ARCADE: says its answers in turn (the last one again and again), keeps
/// the requests and the hosts it got.
#[derive(Default)]
struct Fake {
    says: Mutex<Vec<String>>,
    got: Mutex<Vec<(String, Value)>>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let (run, n) = args.last().unwrap().rsplit_once(' ').unwrap();
        assert!(run.starts_with("sudo -n python3 -I -c "), "{run}");
        let n: usize = n.parse().unwrap();
        let program = String::from_utf8_lossy(&stdin[..n]).into_owned();
        assert!(
            program.contains("X-FlynnOS-Key"),
            "the tv program went along"
        );
        self.got
            .lock()
            .unwrap()
            .push((args.join(" "), serde_json::from_slice(&stdin[n..]).unwrap()));
        Ok(Raw {
            status: 0,
            stdout: {
                let mut says = self.says.lock().unwrap();
                let next = if says.len() > 1 {
                    says.remove(0)
                } else {
                    says.first().cloned().unwrap_or_default()
                };
                format!("{next}\n").into_bytes()
            },
            stderr: String::new(),
        })
    }
}

struct Rig {
    core: Core<MemStore>,
    fake: Arc<Fake>,
}

const PIN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A blob store of its own for each rig.
fn uploads() -> flynnos_mcp::blobs::Uploads {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fmtv-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("root")).unwrap();
    flynnos_mcp::blobs::Uploads::new(
        dir.join("blobs"),
        &[dir.join("root")],
        None,
        flynnos_mcp::blobs::DEFAULT_QUOTA,
    )
    .unwrap()
}

const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn rig() -> Rig {
    rig_with(None)
}

/// With `ha`, a made-up Home Assistant on this port, on the list and ready.
fn rig_with(ha: Option<u16>) -> Rig {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let fake = Arc::new(Fake::default());
    let reach = Reach::with_carry(std::path::Path::new("/nowhere"), fake.clone());
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_reach(Some(Arc::new(reach)))
    .with_uploads(uploads());
    // The hook exists only with debug assertions. The nightly release build
    // (virtual-arcade) waits the real time and checks the same things.
    #[cfg(debug_assertions)]
    let core = core.with_test_pin_wait(std::time::Duration::ZERO);
    let core = match ha {
        Some(port) => core.with_ha_on(ha_key_file(), &[port]),
        None => core,
    };
    let r = Rig { core, fake };
    // ARCADE itself, ready
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "arcade",
            "system": "Synthetic Linux", "addresses": ["localhost"]}}),
        "k-create-arcade",
    );
    r.ok("device", json!({"do": "accept", "device": "arcade"}));
    if ha.is_some() {
        r.write(
            json!({"op": "create", "kind": "device", "fields": {"name": "hass",
                "system": "Home Assistant OS (synthetic)", "addresses": ["127.0.0.1"]}}),
            "k-create-hass",
        );
        r.ok("device", json!({"do": "accept", "device": "hass"}));
    }
    r
}

const HA_KEY: &str = "synthetic-home-assistant-key";

/// The key in a folder of its own: the file that names its device lands
/// beside it, so no two tests share that one (FT-1718).
fn ha_key_file() -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fmtv-ha-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("ha-token");
    std::fs::write(&p, HA_KEY).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    p
}

#[test]
fn each_home_assistant_key_has_a_folder_of_its_own() {
    assert_ne!(ha_key_file().parent(), ha_key_file().parent());
}

/// A Home Assistant that gives each HTTP request the next answer and hands
/// back what it was asked.
fn fake_ha(answers: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let mut asked = Vec::new();
        let mut answers = answers.into_iter();
        let mut next = answers.next();
        while let Some(a) = next.take() {
            let (mut s, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 4096];
            loop {
                let n = s.read(&mut b).unwrap_or(0);
                got.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&got).into_owned();
                let whole = t.split_once("\r\n\r\n").is_some_and(|(h, body)| {
                    h.lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .is_none_or(|n| body.len() >= n.parse().unwrap())
                });
                if n == 0 || whole {
                    break;
                }
            }
            // opening only looks whether somebody answers
            if got.is_empty() {
                next = Some(a);
                continue;
            }
            asked.push(String::from_utf8(got).unwrap());
            s.write_all(a.as_bytes()).unwrap();
            next = answers.next();
        }
        asked
    });
    (port, h)
}

/// One pairing's answers from Home Assistant: the ADB command, its state,
/// the log read, its state with `log`.
fn ha_pairing(log: &str) -> Vec<String> {
    let ok = "HTTP/1.1 200 OK\r\n\r\n[]".to_owned();
    let state = |r: &str| {
        format!(
            "HTTP/1.1 200 OK\r\n\r\n{}",
            json!({"state": "on", "attributes": {"adb_response": r}})
        )
    };
    vec![ok.clone(), state(""), ok, state(log)]
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> (Value, bool) {
        let r = self
            .core
            .call(name, args.as_object().cloned(), &common::agent("desk-a"));
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (v, err) = self.call(name, args);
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
    /// A screen called `name`, waiting; `ready` has Flynn approve it on the Portal.
    fn screen(&self, name: &str, ready: bool) -> String {
        let p = self.ok(
            "plan",
            json!({"ops": [{"op": "create", "kind": "device", "fields": {"name": name,
                "reach": "screen", "addresses": ["192.0.2.60"], "screen_pin": PIN,
                "ha_entity": "media_player.synthetic_tv"}}]}),
        );
        let made = self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-create-{name}")}),
        );
        let id = made["data"]["created_ids"][0].as_str().unwrap().to_owned();
        if ready {
            let ops = self
                .core
                .tron
                .reader()
                .read(|v, _| flynnos_tron::device_accept::accept_ops(v, &id, None))
                .unwrap()
                .1;
            let me =
                flynnos_tron::principal::Principal::web_owner("flynn", "portal:1", "pk-synthetic");
            let plan = self.core.tron.plan(&me, &ops, None).unwrap();
            self.core
                .tron
                .apply(&me, plan.n, &format!("k-flynn-{id}"))
                .unwrap();
        }
        id
    }
    /// Store `base64` as a file; its blob id.
    fn upload(&self, base64: &str, filename: &str) -> String {
        let v = self.ok(
            "upload",
            json!({"files": [{"base64": base64, "filename": filename}],
                "idempotency_key": format!("k-upload-{filename}")}),
        );
        v["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
    }
    fn says(&self, s: Value) {
        *self.fake.says.lock().unwrap() = vec![s.to_string()];
    }
    fn says_in_turn(&self, all: &[Value]) {
        *self.fake.says.lock().unwrap() = all.iter().map(Value::to_string).collect();
    }
    fn sent(&self) -> Vec<Value> {
        self.fake
            .got
            .lock()
            .unwrap()
            .iter()
            .map(|g| g.1.clone())
            .collect()
    }
    fn records(&self) -> String {
        self.core.store.read_chain(|v, l| {
            v.device_actions
                .values()
                .map(|d| {
                    serde_json::to_value(d.full_rec(l).unwrap())
                        .unwrap()
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    }
}

#[test]
fn a_show_goes_to_the_one_ready_screen_through_arcade_and_is_recorded_without_its_words() {
    let r = rig();
    let id = r.screen("hall tv", true);
    r.says(json!({"ok": true, "status": 200, "drawn_ms": 40, "total_ms": 90}));
    let v = r.ok(
        "tv",
        json!({"do": "show", "text": "a private grocery list", "why": "synthetic try"}),
    );
    assert_eq!(
        (&v["screen"], &v["drawn_ms"]),
        (&json!(id), &json!(40)),
        "{v}"
    );
    let sent = r.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (
            &sent[0]["do"],
            &sent[0]["host"],
            &sent[0]["pin"],
            &sent[0]["port"]
        ),
        (
            &json!("text"),
            &json!("192.0.2.60"),
            &json!(PIN),
            &json!(8765)
        )
    );
    // to ARCADE, never to the screen's own address over SSH
    assert!(r.fake.got.lock().unwrap()[0].0.contains("localhost"));
    let rec = r.records();
    assert!(
        rec.contains("tv.text") && rec.contains("synthetic try"),
        "{rec}"
    );
    assert!(!rec.contains("grocery"), "the words are not kept: {rec}");
}

#[test]
fn an_item_is_shown_by_its_title_and_body_and_a_page_by_its_address() {
    let r = rig();
    r.screen("hall tv", true);
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "fields": {"subject": "Fix the shed light", "body": "Use the 5 m cable."}}]}),
    );
    let made = r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-create-task"}),
    );
    let task = made["data"]["created_ids"][0].as_str().unwrap().to_owned();
    r.says(json!({"ok": true, "status": 200}));
    r.ok(
        "tv",
        json!({"do": "show", "screen": "Hall TV", "item": task, "why": "synthetic"}),
    );
    let body = r.sent()[0]["body"].as_str().unwrap().to_owned();
    assert!(
        body.starts_with(&task)
            && body.contains("Fix the shed light")
            && body.contains("5 m cable"),
        "{body}"
    );

    r.ok(
        "tv",
        json!({"do": "show", "url": "http://192.0.2.5:8123/power?x=1", "width": 1920, "bare": true, "fit": true, "why": "synthetic"}),
    );
    let s = &r.sent()[1];
    assert_eq!(
        (&s["do"], &s["width"], &s["bare"], &s["fit"]),
        (&json!("web"), &json!(1920), &json!(true), &json!(true))
    );
    let rec = r.records();
    assert!(
        rec.contains("a page from 192.0.2.5") && !rec.contains("power?x"),
        "{rec}"
    );
}

#[test]
fn nothing_is_sent_without_why_one_thing_and_a_ready_screen() {
    let r = rig();
    let (v, err) = r.call("tv", json!({"do": "show", "text": "hi", "why": "x"}));
    assert!(err && v["error"]["code"] == "not_found", "{v}");
    r.screen("hall tv", false);
    let (v, err) = r.call("tv", json!({"do": "show", "text": "hi", "why": "x"}));
    assert!(err && v.to_string().contains("waits for Flynn"), "{v}");
    let l = r.ok("tv", json!({"do": "list"}));
    assert_eq!(l["screens"], json!([]), "{l}");
    r.screen("den tv", true);
    for bad in [
        json!({"do": "show", "text": "hi"}),
        json!({"do": "show", "text": "hi", "url": "https://a.example/", "why": "x"}),
        json!({"do": "show", "url": "javascript:alert(1)", "why": "x"}),
        json!({"do": "show", "url": "https://a.example/", "width": 50, "why": "x"}),
        json!({"do": "shout", "why": "x"}),
    ] {
        let (v, err) = r.call("tv", bad.clone());
        assert!(
            err && v["error"]["code"] == "invalid_argument",
            "{bad}: {v}"
        );
    }
    assert!(r.sent().is_empty(), "nothing went to ARCADE");
    assert!(r.records().is_empty(), "nothing was recorded");
}

#[test]
fn a_screen_that_does_not_answer_is_said_in_plain_words() {
    let r = rig();
    r.screen("hall tv", true);
    r.says(
        json!({"ok": false, "error": "the screen did not answer (OSError)", "unreachable": true}),
    );
    let (v, err) = r.call(
        "tv",
        json!({"do": "show", "text": "hi", "why": "synthetic"}),
    );
    assert!(err && v["error"]["code"] == "unavailable", "{v}");
    let m = v["error"]["message"].as_str().unwrap();
    // this FlynnOS has no Home Assistant key, so it could not be woken
    assert!(m.contains("did not answer") && m.contains("woken"), "{m}");
    let rec = r.records();
    assert!(
        rec.contains("did not answer"),
        "the outcome is recorded: {rec}"
    );
}

#[test]
fn a_page_the_tv_could_not_load_is_an_error_not_drawn() {
    let r = rig();
    r.screen("hall tv", true);
    r.says(json!({"ok": false, "status": 422,
        "error": "the TV could not load it: net::ERR_CONNECTION_REFUSED"}));
    let (v, err) = r.call(
        "tv",
        json!({"do": "show", "url": "http://192.0.2.10:8123/", "why": "synthetic"}),
    );
    assert!(err && v["error"]["code"] == "invalid_argument", "{v}");
    assert_eq!(v["error"]["page_failed"], true, "{v}");
    assert!(v.get("drawn_ms").is_none(), "{v}");
    let m = v["error"]["message"].as_str().unwrap();
    assert!(
        m.starts_with("the TV could not load it: net::ERR_CONNECTION_REFUSED"),
        "{m}"
    );
    let rec = r.records();
    assert!(
        rec.contains("ERR_CONNECTION_REFUSED"),
        "the outcome is recorded: {rec}"
    );

    // anything else the screen says stays an unavailable screen
    r.says(json!({"ok": false, "status": 422, "error": "the screen could not show it"}));
    let (v, err) = r.call(
        "tv",
        json!({"do": "show", "url": "http://192.0.2.10:8123/", "why": "synthetic"}),
    );
    assert!(err && v["error"]["code"] == "unavailable", "{v}");
}

#[test]
fn a_stored_picture_or_pdf_page_goes_as_its_bytes_and_is_recorded_by_kind_and_size() {
    let r = rig();
    r.screen("hall tv", true);
    let png = r.upload(PNG_1X1, "dot.png");
    r.says(json!({"ok": true, "status": 200, "drawn_ms": 30}));
    r.ok(
        "tv",
        json!({"do": "show", "file": png, "why": "synthetic photo"}),
    );
    let s = &r.sent()[0];
    assert_eq!(
        (&s["do"], &s["data"], &s["page"]),
        (&json!("picture"), &json!(PNG_1X1), &Value::Null)
    );
    // %PDF-1.4, a made-up three-page PDF as far as this test is concerned
    let pdf = r.upload("JVBERi0xLjQKJSVFT0YK", "manual.pdf");
    r.says(json!({"ok": true, "status": 200, "page": 2, "pages": 3}));
    let v = r.ok(
        "tv",
        json!({"do": "show", "file": pdf.trim_start_matches("blob:"), "page": 2, "why": "synthetic manual"}),
    );
    assert_eq!((&v["page"], &v["pages"]), (&json!(2), &json!(3)), "{v}");
    let s = &r.sent()[1];
    assert_eq!((&s["do"], &s["page"]), (&json!("pdf"), &json!(2)));
    let rec = r.records();
    assert!(
        rec.contains("tv.picture") && rec.contains("a picture, 1 KB"),
        "{rec}"
    );
    assert!(rec.contains("page 2 of a PDF"), "{rec}");
    assert!(!rec.contains(PNG_1X1), "the bytes are not kept: {rec}");

    let words = r.upload("aGVsbG8gdGhlcmUK", "note.txt");
    for (bad, code) in [
        (
            json!({"do": "show", "file": png, "page": 2, "why": "x"}),
            "invalid_argument",
        ),
        (
            json!({"do": "show", "file": png, "text": "hi", "why": "x"}),
            "invalid_argument",
        ),
        (
            json!({"do": "show", "file": "blob:sha256:nothex", "why": "x"}),
            "invalid_argument",
        ),
        (
            json!({"do": "show", "file": pdf, "page": 0, "why": "x"}),
            "invalid_argument",
        ),
        (
            json!({"do": "show", "file": words, "why": "x"}),
            "invalid_argument",
        ),
        (
            json!({"do": "show", "file": format!("sha256:{}", "0".repeat(64)), "why": "x"}),
            "not_found",
        ),
    ] {
        let (v, err) = r.call("tv", bad.clone());
        assert!(err && v["error"]["code"] == code, "{bad}: {v}");
    }
    assert_eq!(r.sent().len(), 2, "nothing more went to ARCADE");
}

#[test]
fn list_shows_the_ready_and_the_waiting_screens() {
    let r = rig();
    let ready = r.screen("hall tv", true);
    let waiting = r.screen("den tv", false);
    let l = r.ok("tv", json!({"do": "list"}));
    assert_eq!(
        l["screens"],
        json!([{"id": ready, "name": "hall tv"}]),
        "{l}"
    );
    assert_eq!(l["waiting"], json!([format!("{waiting} den tv")]), "{l}");
}

#[test]
fn text_and_an_item_together_and_a_youtube_link_the_app_refuses_are_refused() {
    let r = rig();
    r.screen("hall tv", true);
    for bad in [
        json!({"do": "show", "text": "hi", "item": "FT-1", "why": "x"}),
        json!({"do": "show", "youtube": "http://www.youtube.com/watch?v=x", "why": "x"}),
        json!({"do": "show", "youtube": "https://m.youtube.com/watch?v=x", "why": "x"}),
    ] {
        let (v, err) = r.call("tv", bad.clone());
        // FT-1 does not exist: not_found would also do, as long as nothing is sent
        assert!(err, "{bad}: {v}");
    }
    assert!(r.sent().is_empty());
}

#[test]
fn an_item_is_recorded_by_its_id_and_size_never_its_words() {
    let r = rig();
    r.screen("hall tv", true);
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "fields": {"subject": "Private subject"}}]}),
    );
    let made = r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-create-task-2"}),
    );
    let task = made["data"]["created_ids"][0].as_str().unwrap().to_owned();
    r.says(json!({"ok": true, "status": 200}));
    r.ok(
        "tv",
        json!({"do": "show", "item": task, "why": "synthetic"}),
    );
    let (v, err) = r.call(
        "tv",
        json!({"do": "show", "item": task, "text": "x", "why": "synthetic"}),
    );
    assert!(err && v["error"]["code"] == "invalid_argument", "{v}");
    let rec = r.records();
    assert!(rec.contains(&format!("item {task}, ")), "{rec}");
    assert!(!rec.contains("Private subject"), "{rec}");
}

#[test]
fn pairing_reads_the_pin_through_home_assistant_and_lists_the_tv_as_waiting_once() {
    const PIN2: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    let code = "00112233445566778899aabbccddeeff";
    let line = format!("I FlynnOS: pairing open for two minutes; tls sha256 {PIN2}");
    let mut answers = ha_pairing(&line);
    answers.extend(ha_pairing(&line));
    answers.extend(ha_pairing("nothing here"));
    let (port, ha) = fake_ha(answers);
    let r = rig_with(Some(port));
    let prepared = json!({"ok": true, "code": code});
    r.says_in_turn(&[
        prepared.clone(),
        json!({"ok": true}),
        prepared.clone(),
        json!({"ok": true}),
        prepared,
    ]);
    let pair = json!({"do": "pair", "name": "bedroom tv",
        "entity": "media_player.synthetic_bedroom", "address": "10.255.0.9"});

    // not on the home network, or no media player: nothing is asked
    for bad in [
        json!({"do": "pair", "name": "x", "entity": "media_player.synthetic", "address": "192.0.2.9"}),
        json!({"do": "pair", "name": "x", "entity": "light.synthetic", "address": "10.255.0.9"}),
    ] {
        let (v, err) = r.call("tv", bad.clone());
        assert!(
            err && v["error"]["code"] == "invalid_argument",
            "{bad}: {v}"
        );
    }
    assert!(r.sent().is_empty());

    let v = r.ok("tv", pair.clone());
    assert_eq!(
        (&v["paired"], &v["state"], &v["screen_pin"]),
        (&json!("bedroom tv"), &json!("waiting"), &json!(PIN2)),
        "{v}"
    );
    let shown = v.to_string();
    assert!(!shown.contains(code) && !shown.contains(HA_KEY), "{shown}");
    let sent = r.sent();
    assert_eq!(
        (
            &sent[0]["do"],
            &sent[1]["do"],
            &sent[1]["pin"],
            &sent[1]["host"],
            &sent[1]["code"]
        ),
        (
            &json!("pair_prepare"),
            &json!("pair"),
            &json!(PIN2),
            &json!("10.255.0.9"),
            &json!(code)
        )
    );
    let listed = |r: &Rig| {
        r.core.store.read(|v, _| {
            v.items
                .values()
                .filter(|it| it.fields.get("screen_pin") == Some(&json!(PIN2)))
                .map(|it| {
                    (
                        it.fields["state"].clone(),
                        it.fields["reach"].clone(),
                        it.fields["ha_entity"].clone(),
                    )
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        listed(&r),
        vec![(
            json!("waiting"),
            json!("screen"),
            json!("media_player.synthetic_bedroom")
        )]
    );

    // the same TV again: a new key on ARCADE, no second record
    let v = r.ok("tv", pair.clone());
    assert!(v["again"].is_string(), "{v}");
    assert_eq!(listed(&r).len(), 1);

    // the app did not open pairing: said plainly, nothing listed
    let (v, err) = r.call("tv", pair);
    assert!(err && v["error"]["code"] == "unavailable", "{v}");
    assert!(v.to_string().contains("did not open pairing"), "{v}");
    assert_eq!(r.sent().len(), 5, "no pair request without a pin");

    let asked = ha.join().unwrap();
    assert!(asked[0].starts_with("POST /api/services/androidtv/adb_command"));
    assert!(
        asked[0].contains(code),
        "the code opens the window: {}",
        asked[0]
    );
    assert!(asked[1].starts_with("GET /api/states/media_player.synthetic_bedroom"));
    assert!(asked[2].contains("tls sha256"), "{}", asked[2]);
}

/// FT-1611: pairing a TV that moved, or was retired, leaves a waiting record
/// with its address; the record Flynn said yes to is not touched.
#[test]
fn pairing_a_tv_that_moved_or_was_retired_leaves_a_record_to_approve() {
    let line = format!("I FlynnOS: pairing open for two minutes; tls sha256 {PIN}");
    let mut answers = ha_pairing(&line);
    answers.extend(ha_pairing(&line));
    answers.extend(ha_pairing(&line));
    let (port, ha) = fake_ha(answers);
    let r = rig_with(Some(port));
    let id = r.screen("hall tv", true);
    let prepared = json!({"ok": true, "code": "00112233445566778899aabbccddeeff"});
    r.says_in_turn(&[
        prepared.clone(),
        json!({"ok": true}),
        prepared.clone(),
        json!({"ok": true}),
        prepared,
        json!({"ok": true}),
    ]);
    let pair = |a: &str| {
        json!({"do": "pair", "name": "den tv",
            "entity": "media_player.synthetic_tv", "address": a})
    };
    let listed = |r: &Rig| {
        r.core.store.read(|v, _| {
            v.items
                .values()
                .filter(|it| !it.voided && it.fields.get("screen_pin") == Some(&json!(PIN)))
                .map(|it| {
                    (
                        it.fields["name"].clone(),
                        it.fields["state"].clone(),
                        it.fields["addresses"].clone(),
                    )
                })
                .collect::<Vec<_>>()
        })
    };

    let v = r.ok("tv", pair("10.255.0.9"));
    assert_eq!(
        (&v["state"], &v["replaces"]),
        (&json!("waiting"), &json!(id)),
        "{v}"
    );
    assert_eq!(
        listed(&r),
        [
            (json!("hall tv"), json!("ready"), json!(["192.0.2.60"])),
            (json!("hall tv"), json!("waiting"), json!(["10.255.0.9"]))
        ]
    );
    let v_new = |r: &Rig| {
        r.core.store.read(|v, _| {
            let it = v
                .items
                .values()
                .rfind(|it| it.fields.get("screen_pin") == Some(&json!(PIN)))
                .unwrap();
            flynnos_items::ids::display(it.id)
        })
    };
    // moved again before the yes: the first waiting record stays, a second
    // one names it
    r.ok("tv", pair("10.255.0.10"));
    assert_eq!(
        listed(&r),
        [
            (json!("hall tv"), json!("ready"), json!(["192.0.2.60"])),
            (json!("hall tv"), json!("waiting"), json!(["10.255.0.9"])),
            (json!("hall tv"), json!("waiting"), json!(["10.255.0.10"]))
        ]
    );
    // the yes, then retired: pairing it again brings it back to be approved
    let new = v_new(&r);
    let ops = r
        .core
        .tron
        .reader()
        .read(|v, _| flynnos_tron::device_accept::accept_ops(v, &new, Some(&id)))
        .unwrap()
        .1;
    let me = flynnos_tron::principal::Principal::web_owner("flynn", "portal:1", "pk-synthetic");
    let plan = r.core.tron.plan(&me, &ops, None).unwrap();
    r.core.tron.apply(&me, plan.n, "k-flynn-moved").unwrap();
    let ver = r.ok("get", json!({"ids": [id]}))["items"][0]["v"].clone();
    r.write(
        json!({"op": "update", "id": id, "expected_version": ver,
            "set": {"state": "retired"}, "reason": "synthetic check"}),
        "k-retire-tv",
    );
    let v = r.ok("tv", pair("10.255.0.10"));
    assert_eq!(v["state"], "waiting", "{v}");
    let at = json!(["10.255.0.10"]);
    assert_eq!(
        listed(&r),
        [
            (json!("hall tv"), json!("retired"), at.clone()),
            (json!("hall tv"), json!("waiting"), json!(["10.255.0.9"])),
            (json!("den tv"), json!("waiting"), at)
        ]
    );
    ha.join().unwrap();
}

/// FT-997: status says in plain fields whether the TV answers, whether the
/// FlynnOS app is in front, and what FlynnOS last showed there.
#[test]
fn a_status_says_in_plain_words_what_the_screen_is_doing() {
    let r = rig();
    r.screen("hall tv", true);
    r.says(json!({"ok": true, "status": 200, "front": false, "resting": false, "api": 30}));
    let v = r.ok("tv", json!({"do": "status"}));
    assert_eq!(v["answers"], true, "{v}");
    assert_eq!(v["app_in_front"], false, "{v}");
    assert_eq!(v["app_api_level"], 30, "{v}");
    assert!(v.get("front").is_none() && v.get("api").is_none(), "{v}");
    assert!(v.get("last_shown").is_none(), "{v}");
    let say = v["say"].as_str().unwrap();
    assert!(
        say.contains("not in front") && say.contains("nothing was shown"),
        "{v}"
    );

    r.says(json!({"ok": true, "status": 200}));
    r.ok(
        "tv",
        json!({"do": "show", "text": "a private note", "why": "synthetic"}),
    );
    r.says(json!({"ok": true, "status": 200, "front": true, "resting": false}));
    let v = r.ok("tv", json!({"do": "status"}));
    assert_eq!(v["app_in_front"], true, "{v}");
    assert!(v["last_shown"]["what"].is_string(), "{v}");
    assert!(v["last_shown"]["at"].is_string(), "{v}");
    assert!(!v.to_string().contains("a private note"), "{v}");

    // FT-1913: the same once the show's record is old enough to be trimmed
    let before = v["last_shown"].clone();
    let who = flynnos_tron::Principal::mcp("claude", "s1");
    for n in 0..flynnos_items::model::DEVICE_FULL {
        r.core
            .tron
            .sent_intent(&who, "DV-1", "shell.run", &format!("echo {n}"), "filler")
            .unwrap();
    }
    r.core.store.read(|v, _| {
        let shown = v
            .device_actions
            .values()
            .find(|d| d.rec.phase == "intent" && d.rec.action.starts_with("tv."))
            .unwrap();
        assert!(shown.trimmed());
    });
    let v = r.ok("tv", json!({"do": "status"}));
    assert_eq!(v["last_shown"], before, "{v}");
}
