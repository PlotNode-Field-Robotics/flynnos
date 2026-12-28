//! FT-1367 in Kora: planned work registered on ARCADE. A silence that
//! planned work explains gets no incident, alert or plan until the work ends
//! (FT-1678); one still there then gets them; a file that not only the right user could have written is
//! not believed. Synthetic data only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::batch::{self, Batch};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::planned::Window;
use kora_core::wire::Heartbeat;
use ring::signature::{Ed25519KeyPair, KeyPair};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-planned-{tag}-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Dir;

impl DeviceDirectory for Dir {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        match id {
            "DV-6" | "DV-10" | "DV-13" => Some(DeviceInfo {
                id: id.into(),
                name: "box".into(),
                ready: true,
            }),
            _ => None,
        }
    }
}

fn open(dir: &Path) -> Kora {
    open_at(dir, T0)
}

fn open_at(dir: &Path, now: i64) -> Kora {
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    Kora::open(
        KoraConfig {
            enabled: true,
            batches_per_min: 1000,
            events_per_min: 100_000,
            ..KoraConfig::default()
        },
        &dir.join("kora"),
        Arc::new(Dir),
        Arc::new(kora::store::utc_day),
        log,
        now,
    )
    .unwrap()
}

fn keypair() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
}

fn key_hex(k: &Ed25519KeyPair) -> String {
    batch::hex(k.public_key().as_ref())
}

fn post(kora: &Kora, k: &Ed25519KeyPair, b: &Batch, now: i64) -> kora::Reply {
    let body = serde_json::to_vec(b).unwrap();
    kora.ingest(&key_hex(k), &batch::sign(k, &body), &body, now)
}

fn batch_of(device: &str, id: &str, events: Vec<Event>, hbs: Vec<Heartbeat>, now: i64) -> Batch {
    Batch {
        v: batch::BATCH_V,
        device: device.into(),
        batch_id: id.into(),
        sent_ms: now,
        events,
        heartbeats: hbs,
        would_haves: Vec::new(),
    }
}

fn hb(
    device: &str,
    seq: u64,
    now: i64,
    units: Option<kora_core::reality::UnitReport>,
) -> Heartbeat {
    Heartbeat {
        v: kora_core::wire::HEARTBEAT_V,
        device: device.into(),
        time_ms: now,
        seq,
        tentacle_version: "0.3.30".into(),
        interval_ms: 60_000,
        uptime_s: 100,
        spool_depth: 0,
        spool_dropped: 0,
        parked: 0,
        held: 0,
        collectors: BTreeMap::new(),
        units,
        state: None,
    }
}

fn enrol(kora: &Kora, device: &str, now: i64) -> Ed25519KeyPair {
    let k = keypair();
    let r = post(
        kora,
        &k,
        &batch_of(device, "b-hello", vec![], vec![], now),
        now,
    );
    assert_eq!(r.status, 403, "{r:?}");
    let fp = batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap());
    kora.accept(device, &fp[..8], now).unwrap();
    k
}

fn window_for(device: &str, what: &str, start: i64, end: i64) -> Window {
    Window {
        who: "fleet-updater".into(),
        what: what.into(),
        device: device.into(),
        units: vec!["tentacle.service".into()],
        start_ms: start,
        end_ms: end,
    }
}

fn put(dir: &Path, name: &str, text: &str, mode: u32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let d = dir.join("kora").join("planned");
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join(name);
    std::fs::write(&p, text).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    p
}

fn silence_plans(kora: &Kora) -> usize {
    kora.with_real(|e| {
        e.would_haves()
            .filter(|w| w.plan.playbook == "heartbeat_missing" && w.plan.device == "DV-13")
            .count()
    })
}

fn silence_incidents(kora: &Kora, now: i64) -> usize {
    let v = kora.incidents_view(true, "real", 10, now);
    v["incidents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "silence")
        .count()
}

fn silent_since_first_heartbeat() -> (Tmp, Kora, Ed25519KeyPair) {
    let t = Tmp::new("silence");
    let kora = open(t.path());
    let k = enrol(&kora, "DV-13", T0);
    let r = post(
        &kora,
        &k,
        &batch_of("DV-13", "b-1", vec![], vec![hb("DV-13", 1, T0, None)], T0),
        T0,
    );
    assert_eq!(r.status, 200);
    (t, kora, k)
}

#[test]
fn a_silence_the_work_explains_waits_for_the_end_and_is_then_raised() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 12 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    // silent for four minutes, inside the window: nothing yet
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 4 * MIN), 0);
    assert_eq!(silence_plans(&kora), 0);
    assert_eq!(kora.take_alerts(), 0);
    kora.tick(T0 + 8 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 8 * MIN), 0, "still inside");
    assert_eq!(kora.take_alerts(), 0);
    // the window ends and the device is still silent: now all of it
    kora.tick(T0 + 12 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 12 * MIN), 1);
    assert_eq!(silence_plans(&kora), 1);
    assert_eq!(kora.take_alerts(), 1);
    // and only once
    kora.tick(T0 + 14 * MIN, None);
    assert_eq!(silence_plans(&kora), 1);
    assert_eq!(kora.take_alerts(), 0);
}

#[test]
fn a_device_that_is_back_by_the_end_gets_nothing() {
    let (t, kora, k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "rollback", T0, T0 + 12 * MIN);
    put(t.path(), "DV-13-rollback.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    let back = T0 + 6 * MIN;
    let r = post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-2",
            vec![],
            vec![hb("DV-13", 2, back, None)],
            back,
        ),
        back,
    );
    assert_eq!(r.status, 200);
    // it keeps speaking until the window is over
    let later = T0 + 12 * MIN;
    let r = post(
        &kora,
        &k,
        &batch_of(
            "DV-13",
            "b-3",
            vec![],
            vec![hb("DV-13", 3, later, None)],
            later,
        ),
        later,
    );
    assert_eq!(r.status, 200);
    kora.tick(T0 + 13 * MIN, None);
    assert_eq!(silence_plans(&kora), 0);
    assert_eq!(silence_incidents(&kora, T0 + 13 * MIN), 0);
    assert_eq!(kora.take_alerts(), 0);
}

#[test]
fn without_a_window_the_silence_is_raised_at_once() {
    let (_t, kora, _k) = silent_since_first_heartbeat();
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_plans(&kora), 1);
    assert_eq!(kora.take_alerts(), 1);
}

#[test]
fn windows_one_after_another_cannot_hide_a_silence_for_more_than_one_window() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 20 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    // the next one starts before the first ends
    let w = window_for("DV-13", "update", T0 + 18 * MIN, T0 + 45 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 29 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 29 * MIN), 0);
    // half an hour without a heartbeat: said, window or not
    kora.tick(T0 + 30 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 30 * MIN), 1);
    assert_eq!(silence_plans(&kora), 1);
    assert_eq!(kora.take_alerts(), 1);
}

fn health(kora: &Kora, now: i64) -> serde_json::Value {
    kora.health_view(now)["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["device"] == "DV-13")
        .unwrap()
        .clone()
}

#[test]
fn a_silence_held_back_reads_silent_in_health_and_says_why() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 25 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + MIN, None);
    assert_eq!(health(&kora, T0 + MIN)["state"], "ok");
    kora.tick(T0 + 20 * MIN, None);
    let d = health(&kora, T0 + 20 * MIN);
    assert_eq!(d["state"], "silent", "{d}");
    assert_eq!(d["silent_explained_by"], "planned_work", "{d}");
    assert_eq!(silence_incidents(&kora, T0 + 20 * MIN), 0);
    // raised: silent, and no work explains it any more
    kora.tick(T0 + 26 * MIN, None);
    let d = health(&kora, T0 + 26 * MIN);
    assert_eq!(d["state"], "silent", "{d}");
    assert!(d.get("silent_explained_by").is_none(), "{d}");
}

#[test]
fn the_briefs_quiet_list_agrees_with_health_about_a_held_silence() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 25 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    let quiet = |at: i64| kora.brief_block(at)["quiet_devices"].clone();
    kora.tick(T0 + MIN, None);
    assert_eq!(quiet(T0 + MIN), serde_json::json!([]));
    kora.tick(T0 + 20 * MIN, None);
    assert_eq!(
        quiet(T0 + 20 * MIN),
        serde_json::json!(["DV-13 (planned work)"])
    );
    kora.tick(T0 + 26 * MIN, None);
    assert_eq!(quiet(T0 + 26 * MIN), serde_json::json!(["DV-13"]));
}

#[test]
fn time_kora_was_down_counts_against_what_windows_may_hide() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 20 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    drop(kora);
    // twenty minutes down, and another window follows the first
    let kora = open_at(t.path(), T0 + 24 * MIN);
    let w = window_for("DV-13", "update", T0 + 18 * MIN, T0 + 45 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 25 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 25 * MIN), 0);
    kora.tick(T0 + 30 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 30 * MIN), 1);
    assert_eq!(kora.take_alerts(), 1);
}

#[test]
fn an_outage_of_koras_longer_than_a_window_raises_nothing_by_itself() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    kora.tick(T0 + MIN, None);
    drop(kora);
    let back = T0 + 41 * MIN;
    let w = window_for("DV-13", "update", back - MIN, back + 10 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    let kora = open_at(t.path(), back);
    // not overdue by her own up time yet
    kora.tick(back, None);
    assert_eq!(silence_incidents(&kora, back), 0);
    assert_eq!(kora.take_alerts(), 0);
}

#[test]
fn a_window_for_another_device_does_not_quiet_it() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-6", "update", T0, T0 + 12 * MIN);
    put(t.path(), "DV-6-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_plans(&kora), 1);
}

#[test]
fn a_window_that_is_not_good_or_not_ours_is_not_believed() {
    use std::os::unix::fs::symlink;
    let good = window_for("DV-13", "update", T0, T0 + 12 * MIN);
    let text = good.to_text();
    let cases: Vec<(&str, String, u32)> = vec![
        // anyone could have written to it
        ("a.window", text.clone(), 0o666),
        ("b.window", text.clone(), 0o620),
        // a kind of work nobody knows
        (
            "c.window",
            text.replace("what=update", "what=anything"),
            0o600,
        ),
        // longer than half an hour
        (
            "d.window",
            text.replace(
                &format!("end={}", (T0 + 12 * MIN) / 1000),
                &format!("end={}", (T0 + 90 * MIN) / 1000),
            ),
            0o600,
        ),
        // no end
        (
            "e.window",
            text.lines()
                .filter(|l| !l.starts_with("end="))
                .collect::<Vec<_>>()
                .join("\n"),
            0o600,
        ),
        // not a window file
        ("f.window", "hello".to_string(), 0o600),
        // wrong name: only .window files are read
        ("g.txt", text.clone(), 0o600),
    ];
    for (name, body, mode) in cases {
        let (t, kora, _k) = silent_since_first_heartbeat();
        put(t.path(), name, &body, mode);
        kora.tick(T0 + 4 * MIN, None);
        assert_eq!(silence_plans(&kora), 1, "{name} must not quiet anything");
    }
    // a link to a good file is not a file
    let (t, kora, _k) = silent_since_first_heartbeat();
    let real = put(t.path(), "real.txt", &text, 0o600);
    symlink(&real, real.with_file_name("link.window")).unwrap();
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_plans(&kora), 1, "a link is not believed");
}

#[test]
fn a_folder_anyone_can_write_to_is_not_believed() {
    use std::os::unix::fs::PermissionsExt;
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 12 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    let d = t.path().join("kora").join("planned");
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777)).unwrap();
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_plans(&kora), 1);
}

#[test]
fn a_silence_held_back_is_still_raised_after_a_restart_of_kora() {
    // updates restart ARCADE's own services, Kora's too
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 12 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_incidents(&kora, T0 + 4 * MIN), 0);
    drop(kora);
    let kora = open(t.path());
    kora.tick(T0 + 8 * MIN, None);
    assert_eq!(silence_plans(&kora), 0, "still inside the window");
    kora.tick(T0 + 13 * MIN, None);
    assert_eq!(silence_plans(&kora), 1, "planned after the end");
    kora.tick(T0 + 14 * MIN, None);
    assert_eq!(silence_plans(&kora), 1, "once");
    // and not again after another restart
    drop(kora);
    let kora = open(t.path());
    kora.tick(T0 + 15 * MIN, None);
    assert_eq!(silence_plans(&kora), 1);
}

#[test]
fn a_reboot_from_the_device_tool_holds_the_silence_then_raises_it() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    // what the device tool writes for `sudo reboot`: device work, no unit
    let w = Window {
        who: "device-tool".into(),
        what: "device_job".into(),
        device: "DV-13".into(),
        units: Vec::new(),
        start_ms: T0,
        end_ms: T0 + 10 * MIN,
    };
    put(t.path(), "DV-13-device_job.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(
        silence_incidents(&kora, T0 + 4 * MIN),
        0,
        "held while it reboots"
    );
    assert_eq!(kora.take_alerts(), 0);
    kora.tick(T0 + 11 * MIN, None);
    assert_eq!(silence_plans(&kora), 1, "still silent at the end: planned");
}

// ---------- FT-1435: the updater ends its window when the work is over ----------

#[test]
fn a_window_ended_early_stops_holding_the_silence() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0, T0 + 25 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_plans(&kora), 0, "held while the work goes on");
    // the work is over: the same file, ending sooner
    let w = window_for("DV-13", "update", T0, T0 + 7 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 6 * MIN, None);
    assert_eq!(silence_plans(&kora), 0, "still settling");
    kora.tick(T0 + 8 * MIN, None);
    assert_eq!(silence_plans(&kora), 1, "not 25 minutes after the start");
    kora.tick(T0 + 26 * MIN, None);
    assert_eq!(silence_plans(&kora), 1, "once");
}

#[test]
fn a_stale_window_from_an_old_run_changes_nothing() {
    let (t, kora, _k) = silent_since_first_heartbeat();
    let w = window_for("DV-13", "update", T0 - 40 * MIN, T0 - 15 * MIN);
    put(t.path(), "DV-13-update.window", &w.to_text(), 0o600);
    kora.tick(T0 + 4 * MIN, None);
    assert_eq!(silence_plans(&kora), 1, "planned on the normal schedule");
}
