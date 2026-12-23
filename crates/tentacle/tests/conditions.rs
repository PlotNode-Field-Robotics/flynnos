//! FT-1558 and FT-1562: a full disk, short memory and a silent job, from
//! the Tentacle's samples to Kora's incidents. Synthetic data only.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kora::engine::{Engine, EngineCfg};
use kora::model::IncidentRecord;
use kora::store::Store;
use kora_core::planned::Window;
use kora_core::planner::PlanContext;
use kora_core::{Event, Planner, Severity, Source};
use tentacle::collectors::Poll;
use tentacle::collectors::metrics::{Metrics, parse_mountinfo, parse_mounts};
use tentacle::collectors::systemd::{
    Systemd, TimerState, UnitInventory, parse_timers, parse_utc_stamp,
};
use tentacle::conditions::FIELD_MOUNT_KEY;
use tentacle::pipeline::{Out, Pipeline, PipelineState, Settings};
use tentacle::sys::FsStat;

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

/// A Tentacle's pipeline and Kora's engine behind it.
struct Rig {
    p: Pipeline,
    kora: Engine,
    units: UnitInventory,
    dir: PathBuf,
    /// Every condition event sent, as `condition subject state`.
    said: Vec<String>,
    /// The playbooks the Tentacle planned with.
    local: Vec<String>,
    /// Every event sent.
    sent: Vec<Event>,
    /// Every would-have sent, as JSON.
    plans: Vec<String>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn settings(os: Option<&str>, units: &UnitInventory) -> Settings {
    let mut s = Settings::new("DV-0");
    s.warmup_ms = 0;
    s.os = os.map(str::to_string);
    s.units = Some(units.clone());
    s
}

fn rig_on(tag: &str, os: Option<&str>) -> Rig {
    // tests start together, and a Mac's clock counts whole microseconds
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tentacle-cond-{tag}-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let units = UnitInventory::new(10 * MIN);
    let cfg = EngineCfg {
        ns: "real",
        window_ms: 30 * MIN,
        cross_min_devices: 2,
    };
    Rig {
        p: Pipeline::new(settings(os, &units), T0).unwrap(),
        kora: Engine::open(cfg, Store::open(&dir).unwrap(), Planner::starter().unwrap()),
        units,
        dir,
        said: Vec::new(),
        local: Vec::new(),
        sent: Vec::new(),
        plans: Vec::new(),
    }
}

fn rig(tag: &str) -> Rig {
    rig_on(tag, None)
}

impl Rig {
    fn take(&mut self, outs: Vec<Out>, t: i64) {
        for o in outs {
            match o {
                Out::Event(e) => {
                    if let (Some(c), Some(s), Some(st)) =
                        (e.field("condition"), e.field("subject"), e.field("state"))
                    {
                        self.said.push(format!("{c} {s} {st}"));
                    }
                    self.kora.process(&e, t);
                    self.sent.push(e);
                }
                Out::WouldHave(w) => {
                    self.plans.push(serde_json::to_string(&w).unwrap());
                    self.local.push(w.playbook);
                }
            }
        }
        self.kora.close_stale(t);
    }

    fn feed(&mut self, e: Event) {
        let t = e.time_ms;
        let outs = self.p.process(e, t);
        self.take(outs, t);
    }

    /// A heartbeat, as Kora gets it.
    fn beat(&mut self, t: i64) {
        self.kora.device_reported("DV-0", 0, t);
    }

    /// The Tentacle starts again with nothing saved.
    fn lose_state(&mut self) {
        self.units = UnitInventory::new(10 * MIN);
        self.p = Pipeline::new(settings(None, &self.units), T0).unwrap();
    }

    fn disk(&mut self, t: i64, mount: &str, pct: f64) {
        self.feed(disk(t, mount, pct));
    }

    fn mem(&mut self, t: i64, pct: f64) {
        self.feed(sample(t, "metrics").with_field("mem_used_pct", format!("{pct:.1}")));
    }

    fn pressure(&mut self, t: i64, level: &str) {
        self.feed(sample(t, "metrics").with_field("memory_pressure", level));
    }

    /// One look at the timers, and the tick that reads it.
    fn look(&mut self, t: i64, timers: &[TimerState]) {
        self.units.set_timers(timers.to_vec(), t);
        let outs = self.p.tick(t);
        self.take(outs, t);
    }

    /// Save, start a new Tentacle from the saved state.
    fn restart(&mut self) {
        let text = serde_json::to_string(&self.p.state().unwrap()).unwrap();
        let st: PipelineState = serde_json::from_str(&text).unwrap();
        self.units = UnitInventory::new(10 * MIN);
        self.p = Pipeline::new(settings(None, &self.units), T0).unwrap();
        let problems = self.p.restore(st);
        assert!(problems.is_empty(), "{problems:?}");
    }

    fn incidents(&self, playbook: &str) -> Vec<IncidentRecord> {
        self.kora
            .incidents()
            .filter(|r| r.playbooks.iter().any(|p| p == playbook))
            .cloned()
            .collect()
    }

    fn open(&self, playbook: &str) -> usize {
        self.incidents(playbook)
            .iter()
            .filter(|r| r.is_open())
            .count()
    }
}

fn sample(t: i64, kind: &str) -> Event {
    Event::new(
        "DV-0",
        Source::Metrics,
        t,
        Severity::Info,
        format!("{kind} sample"),
    )
    .with_field("sample", kind)
}

fn disk(t: i64, mount: &str, pct: f64) -> Event {
    sample(t, "disk")
        .with_field("mount", mount)
        .with_field("used_pct", format!("{pct:.1}"))
}

// ---------- a full disk ----------

#[test]
fn a_full_disk_is_one_incident_that_changing_numbers_do_not_repeat() {
    let mut r = rig("full");
    // already full at the first sample, and stays so for two days
    for i in 0..576 {
        let pct = 91.0 + (i % 9) as f64;
        r.disk(T0 + i * 5 * MIN, "/mnt/media", pct);
    }
    let all = r.incidents("disk_full");
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].is_open(), "a quiet window does not close it");
    assert_eq!(all[0].would_haves.len(), 1, "one plan, reminders add none");
    assert_eq!(r.local, vec!["disk_full".to_string()]);
    // said at the start and once a day after
    assert_eq!(r.said, vec!["disk_full /mnt/media over"; 2]);
    // a trend warning for a disk already reported full would be a second one
    assert_eq!(r.open("disk_filling_trend"), 0);
}

#[test]
fn back_under_closes_it_and_a_value_at_the_limit_does_not_flap() {
    let mut r = rig("hover");
    let mut t = T0;
    let mut feed = |r: &mut Rig, pcts: &[f64]| {
        for p in pcts {
            t += 5 * MIN;
            r.disk(t, "/", *p);
        }
    };
    // one sample over the limit is nothing
    feed(&mut r, &[92.0, 50.0, 92.0, 50.0]);
    assert!(r.said.is_empty(), "{:?}", r.said);
    feed(&mut r, &[90.0, 90.0]);
    assert_eq!(r.said, vec!["disk_full / over"]);
    // hovering around 90: no clear, no second report
    for _ in 0..20 {
        feed(&mut r, &[89.5, 90.5, 87.0, 90.0]);
    }
    assert_eq!(r.said.len(), 1, "{:?}", r.said);
    // one low sample is not enough either
    feed(&mut r, &[60.0, 91.0]);
    assert_eq!(r.open("disk_full"), 1);
    feed(&mut r, &[86.9, 86.0]);
    assert_eq!(r.said.last().unwrap(), "disk_full / cleared");
    assert_eq!(r.open("disk_full"), 0);
    // full again soon after: the same incident comes back, not planned again
    feed(&mut r, &[95.0, 95.0]);
    let all = r.incidents("disk_full");
    assert_eq!(all.len(), 1);
    assert!(all[0].is_open());
    assert_eq!(all[0].reopens, 1);
    assert_eq!(all[0].would_haves.len(), 1);
    assert_eq!(r.local.len(), 1);
}

#[test]
fn each_disk_and_memory_has_its_own_incident() {
    let mut r = rig("two");
    for i in 0..3 {
        let t = T0 + i * 5 * MIN;
        r.disk(t, "/", 99.0);
        r.disk(t, "/mnt/media", 93.0);
    }
    assert_eq!(r.open("disk_full"), 2);
}

#[test]
fn a_restarted_tentacle_still_says_back_under() {
    let mut r = rig("restart");
    r.disk(T0, "/", 95.0);
    r.disk(T0 + 5 * MIN, "/", 95.0);
    assert!(r.p.take_unsaved(), "saved at once");
    r.restart();
    r.disk(T0 + 10 * MIN, "/", 95.0);
    assert_eq!(r.said.len(), 1, "not said again after a restart");
    r.disk(T0 + 15 * MIN, "/", 40.0);
    r.restart();
    r.disk(T0 + 20 * MIN, "/", 40.0);
    assert_eq!(r.said.last().unwrap(), "disk_full / cleared");
    assert_eq!(r.open("disk_full"), 0);
}

#[test]
fn a_full_disk_that_is_unmounted_is_over() {
    let mut r = rig("gone");
    for i in 0..2 {
        let t = T0 + i * 5 * MIN;
        r.disk(t, "/", 40.0);
        r.disk(t, "/mnt/usb", 99.0);
    }
    assert_eq!(r.open("disk_full"), 1);
    for i in 2..12 {
        r.disk(T0 + i * 5 * MIN, "/", 40.0);
    }
    assert_eq!(r.said.last().unwrap(), "disk_full /mnt/usb cleared");
    assert_eq!(r.open("disk_full"), 0);
}

#[test]
fn read_only_mounts_never_alarm() {
    let mut r = rig("ro");
    for i in 0..5 {
        let t = T0 + i * 5 * MIN;
        r.feed(disk(t, "/media/disc", 100.0).with_field("ro", "yes"));
    }
    assert!(r.said.is_empty(), "{:?}", r.said);
    // the PiKVM's image store is read-only between uploads, and fills up
    for i in 5..8 {
        let t = T0 + i * 5 * MIN;
        r.feed(disk(t, "/var/lib/kvmd/msd", 95.0).with_field("ro", "yes"));
    }
    assert_eq!(r.said, vec!["disk_full /var/lib/kvmd/msd over"]);
}

#[test]
fn always_full_file_systems_are_not_even_sampled() {
    let mounts = parse_mountinfo(
        "1 0 7:1 / /snap/core/1 ro - squashfs /dev/loop1 ro\n\
         2 0 11:0 / /media/cd ro - iso9660 /dev/sr0 ro\n\
         3 0 0:50 / /var/lib/docker/overlay2/x/merged rw - overlay overlay rw\n\
         4 0 0:40 / /run rw - tmpfs tmpfs rw\n\
         5 0 8:1 / /boot/ro ro,relatime - ext4 /dev/sda1 ro\n\
         6 0 8:2 / / ro,relatime shared:1 - ext4 /dev/sda2 rw,errors=remount-ro\n\
         7 0 8:3 / /home rw - ext4 /dev/sda3 rw\n\
         8 0 0:41 / /home rw - tmpfs tmpfs rw\n\
         garbage\n",
    );
    let got: Vec<(&str, bool)> = mounts
        .iter()
        .map(|m| (m.target.as_str(), m.read_only))
        .collect();
    // /home is hidden under a later mount: statvfs would not answer for it
    assert_eq!(got, vec![("/boot/ro", true), ("/", false)]);
    // without mountinfo nothing is taken as read-only from the options,
    // which are the sandbox's own
    let fallback = parse_mounts("/dev/sda2 / ext4 ro,nosuid 0 0\n");
    assert!(!fallback[0].read_only);
}

/// The mount table as the Tentacle sees it under `ProtectSystem=strict`:
/// every disk `ro` in the mount options, `rw` in the file system's own.
const SANDBOX: &str = "\
22 1 8:1 / / ro,nosuid,noatime shared:231 master:1 - ext4 /dev/sdX1 rw
30 22 8:1 /var/lib/tentacle /var/lib/tentacle rw,nosuid shared:232 master:1 - ext4 /dev/sdX1 rw
31 22 8:2 / /boot/firmware ro,relatime shared:233 - vfat /dev/sdX2 rw,fmask=0022
32 22 8:17 / /mnt/big\\040data ro,relatime shared:234 master:2 propagate_from:1 - ext4 /dev/sdY1 rw
33 22 8:17 / /srv/second ro,relatime - ext4 /dev/sdY1 rw
34 22 8:33 / /mnt/archive ro,relatime - ext4 /dev/sdZ1 ro
35 22 0:40 / /tmp rw - tmpfs tmpfs rw
";

fn nearly_full(_: &Path) -> Result<FsStat, String> {
    Ok(FsStat {
        total: 100,
        avail: 5,
        free: 5,
        inodes_free: 1000,
    })
}

#[test]
fn a_full_disk_is_reported_from_inside_the_sandbox() {
    let mut r = rig("sandbox");
    std::fs::create_dir_all(r.dir.join("proc/self")).unwrap();
    std::fs::write(r.dir.join("proc/self/mountinfo"), SANDBOX).unwrap();
    // the sandbox's mounts file says `ro` too, and must not be asked
    std::fs::write(
        r.dir.join("proc/self/mounts"),
        "/dev/sdX1 / ext4 ro,nosuid 0 0\n",
    )
    .unwrap();
    let mut metrics = Metrics::new(
        r.dir.join("proc"),
        r.dir.join("sys"),
        Duration::from_secs(60),
        Duration::from_secs(300),
        85.0,
    )
    .with_statvfs(nearly_full);
    for i in 0..2 {
        let mut events = Vec::new();
        metrics.poll("DV-0", T0 + i * 5 * MIN, &mut events).unwrap();
        for e in events {
            r.feed(e);
        }
    }
    assert_eq!(
        r.said,
        vec![
            "disk_full / over",
            "disk_full /boot/firmware over",
            "disk_full /mnt/big data over",
        ]
    );
    assert_eq!(r.open("disk_full"), 3);
    // the unscrubbed mount stays inside
    assert!(r.sent.iter().all(|e| e.field(FIELD_MOUNT_KEY).is_none()));
}

#[test]
fn two_disks_with_one_scrubbed_name_do_not_reset_each_other() {
    let mut r = rig("twins");
    let feed = |r: &mut Rig, i: i64, a: f64, b: f64| {
        let t = T0 + i * 5 * MIN;
        for (raw, pct) in [("/mnt/a", a), ("/mnt/b", b)] {
            r.feed(disk(t, "/mnt/share", pct).with_field(FIELD_MOUNT_KEY, raw));
        }
    };
    // one full, one empty: the empty one does not undo the full one's count
    feed(&mut r, 0, 99.0, 10.0);
    feed(&mut r, 1, 99.0, 10.0);
    assert_eq!(r.said, vec!["disk_full /mnt/share over"]);
    // both full; the first is freed: Kora's one incident stays open
    feed(&mut r, 2, 99.0, 99.0);
    feed(&mut r, 3, 99.0, 99.0);
    feed(&mut r, 4, 10.0, 99.0);
    feed(&mut r, 5, 10.0, 99.0);
    assert!(r.said.iter().all(|s| s.ends_with("over")), "{:?}", r.said);
    assert_eq!(r.open("disk_full"), 1);
    feed(&mut r, 6, 10.0, 10.0);
    feed(&mut r, 7, 10.0, 10.0);
    assert_eq!(r.said.last().unwrap(), "disk_full /mnt/share cleared");
    assert_eq!(r.open("disk_full"), 0);
}

#[test]
fn the_pikvm_image_store_is_one_suggestion() {
    let mut r = rig("msd");
    for i in 0..2 {
        let t = T0 + i * 5 * MIN;
        r.feed(disk(t, "/var/lib/kvmd/msd", 95.0).with_field("ro", "yes"));
    }
    let over = r
        .sent
        .iter()
        .find(|e| e.field("state") == Some("over"))
        .unwrap();
    let ctx = PlanContext {
        now_ms: T0,
        roles: ["pikvm".to_string()].into(),
        ..PlanContext::default()
    };
    assert_eq!(
        Planner::starter().unwrap().matching(over, &ctx),
        vec!["disk_full"]
    );
}

// ---------- the way out when "cleared" is lost ----------

#[test]
fn an_incident_no_longer_reported_closes_and_a_refill_is_new() {
    let mut r = rig("lost");
    r.disk(T0, "/", 99.0);
    r.disk(T0 + 5 * MIN, "/", 99.0);
    r.lose_state();
    // freed meanwhile: no "cleared" is ever sent
    let mut t = T0 + 10 * MIN;
    while t < T0 + DAY {
        r.beat(t);
        r.disk(t, "/", 40.0);
        t += 5 * MIN;
    }
    assert_eq!(r.open("disk_full"), 1, "not before a day and a half");
    while t < T0 + 2 * DAY {
        r.beat(t);
        r.disk(t, "/", 40.0);
        t += 5 * MIN;
    }
    assert_eq!(r.open("disk_full"), 0);
    // months later it fills again: a new incident with its own record
    let later = T0 + 90 * DAY;
    r.disk(later, "/", 99.0);
    r.disk(later + 5 * MIN, "/", 99.0);
    let all = r.incidents("disk_full");
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(r.open("disk_full"), 1);
    assert_eq!(r.kora.would_haves().count(), 2);
}

#[test]
fn reminders_silence_and_planned_work_keep_it_open() {
    // hovering under the limit for days: reminded, so it stays
    let mut r = rig("hovering");
    r.disk(T0, "/", 95.0);
    for i in 1..1440 {
        let t = T0 + i * 5 * MIN;
        r.beat(t);
        r.disk(t, "/", if i < 3 { 95.0 } else { 88.0 });
    }
    assert_eq!(r.open("disk_full"), 1);
    // a silent device sends neither beats nor reminders
    r.beat(T0 + 30 * DAY);
    assert_eq!(r.open("disk_full"), 1);
    // holding back items Kora refused: the reminder may be among them
    for i in 0..600 {
        r.kora
            .device_reported("DV-0", 1, T0 + 30 * DAY + i * 5 * MIN);
    }
    assert_eq!(r.open("disk_full"), 1);
    // planned work: the beats go on, the time does not count
    r.kora.set_windows(vec![Window {
        who: "install".into(),
        what: "update".into(),
        device: "DV-0".into(),
        units: Vec::new(),
        start_ms: T0 + 30 * DAY,
        end_ms: T0 + 40 * DAY,
    }]);
    for i in 0..1440 {
        r.beat(T0 + 30 * DAY + i * 5 * MIN);
    }
    assert_eq!(r.open("disk_full"), 1);
}

// ---------- short memory ----------

#[test]
fn memory_that_stays_short_is_one_incident_until_it_is_fine_again() {
    let mut r = rig("mem");
    let mut t = T0;
    let mut feed = |r: &mut Rig, n: usize, pct: f64| {
        for _ in 0..n {
            t += MIN;
            r.mem(t, pct);
        }
    };
    feed(&mut r, 4, 95.0);
    assert!(r.said.is_empty());
    feed(&mut r, 1, 95.0);
    // hovering: between the two marks changes nothing
    for i in 0..200 {
        feed(&mut r, 1, 86.0 + (i % 12) as f64);
    }
    assert_eq!(r.said, vec!["memory_short memory over"]);
    assert_eq!(r.open("memory_short"), 1);
    assert_eq!(r.incidents("memory_short")[0].would_haves.len(), 1);
    feed(&mut r, 5, 50.0);
    assert_eq!(r.said.last().unwrap(), "memory_short memory cleared");
    assert_eq!(r.open("memory_short"), 0);
}

#[test]
fn memory_peaking_every_hour_is_suggested_at_most_once_a_day() {
    let mut r = rig("peak");
    let peak = |r: &mut Rig, from: i64| {
        for m in 0..60 {
            r.mem(from + m * MIN, if m < 5 { 95.0 } else { 50.0 });
        }
    };
    for h in 0..72 {
        peak(&mut r, T0 + h * HOUR);
    }
    let times: Vec<i64> = r.kora.would_haves().map(|w| w.received_ms).collect();
    assert!((1..=3).contains(&times.len()), "{times:?}");
    assert!(times.windows(2).all(|w| w[1] - w[0] >= DAY), "{times:?}");
    assert!(r.local.len() <= 3, "{:?}", r.local);
    let all = r.incidents("memory_short");
    assert_eq!(all.len(), 1);
    assert!(all[0].would_haves.len() <= 3);
    // clear for two days: the next peak is a new trouble
    let before = times.len();
    peak(&mut r, T0 + 120 * HOUR);
    assert_eq!(r.kora.would_haves().count(), before + 1);
    assert_eq!(r.incidents("memory_short")[0].would_haves.len(), 1);
}

#[test]
fn a_mac_counts_only_critical_pressure() {
    let mut r = rig_on("mac", Some("macos"));
    for i in 0..30 {
        let t = T0 + i * MIN;
        r.mem(t, 98.0);
        r.pressure(t + 1, "warn");
    }
    assert!(r.said.is_empty(), "{:?}", r.said);
    for i in 30..36 {
        r.pressure(T0 + i * MIN, "critical");
    }
    assert_eq!(r.open("memory_short"), 1);
    for i in 36..42 {
        r.pressure(T0 + i * MIN, "normal");
    }
    assert_eq!(r.open("memory_short"), 0);
}

// ---------- a job that stopped ----------

fn timer(unit: &str, last_run_ms: i64) -> TimerState {
    TimerState {
        unit: unit.into(),
        starts: unit.replace(".timer", ".service"),
        last_run_ms: Some(last_run_ms),
        watched: true,
        running: true,
        every_s: None,
    }
}

/// Look every 5 minutes over `from..to` at one timer that fires every
/// `every` until `stops`.
fn run_timer(r: &mut Rig, unit: &str, every: i64, from: i64, to: i64, stops: i64) {
    let mut t = from;
    while t < to {
        let last = T0 + (t.min(stops) - T0) / every * every;
        r.look(t, &[timer(unit, last)]);
        t += 5 * MIN;
    }
}

#[test]
fn a_daily_backup_that_stops_is_said_once_and_ends_when_it_runs() {
    let mut r = rig("backup");
    let stops = T0 + 10 * DAY;
    run_timer(&mut r, "nas-backup.timer", DAY, T0, T0 + 20 * DAY, stops);
    // said when it is missed and once a day after: one incident
    assert!(r.said.len() > 1);
    assert!(
        r.said
            .iter()
            .all(|s| s == "job_silent nas-backup.timer over"),
        "{:?}",
        r.said
    );
    assert_eq!(r.incidents("backup_silent")[0].would_haves.len(), 1);
    assert_eq!(r.open("backup_silent"), 1);
    assert_eq!(
        r.open("timer_missed"),
        0,
        "a backup is said once, not twice"
    );
    assert_eq!(r.local, vec!["backup_silent".to_string()]);
    // it runs again
    let t = T0 + 20 * DAY;
    r.look(t, &[timer("nas-backup.timer", t)]);
    assert_eq!(
        r.said.last().unwrap(),
        "job_silent nas-backup.timer cleared"
    );
    assert_eq!(r.open("backup_silent"), 0);
}

#[test]
fn a_stopped_timer_is_missed_after_a_restart_of_the_tentacle_too() {
    let mut r = rig("weekly");
    let stops = T0 + 42 * DAY;
    run_timer(&mut r, "fstrim.timer", 7 * DAY, T0, T0 + 36 * DAY, stops);
    r.restart();
    run_timer(
        &mut r,
        "fstrim.timer",
        7 * DAY,
        T0 + 36 * DAY,
        stops + 10 * DAY,
        stops,
    );
    assert!(
        r.said.is_empty(),
        "not before one and a half weeks: {:?}",
        r.said
    );
    run_timer(
        &mut r,
        "fstrim.timer",
        7 * DAY,
        stops + 10 * DAY,
        stops + 14 * DAY,
        stops,
    );
    assert!(
        r.said.iter().all(|s| s == "job_silent fstrim.timer over") && !r.said.is_empty(),
        "{:?}",
        r.said
    );
    assert_eq!(r.open("timer_missed"), 1);
}

#[test]
fn a_job_seen_too_few_times_is_never_late() {
    let mut r = rig("few");
    run_timer(&mut r, "new.timer", DAY, T0, T0 + 20 * DAY, T0 + 3 * DAY);
    assert!(r.said.is_empty(), "{:?}", r.said);
}

#[test]
fn a_device_that_was_off_or_asleep_does_not_alarm() {
    let mut r = rig("off");
    run_timer(&mut r, "a.timer", HOUR, T0, T0 + 10 * DAY, i64::MAX);
    // off for five days; the first looks after still show the old run
    let back = T0 + 15 * DAY;
    r.look(back, &[timer("a.timer", T0 + 10 * DAY)]);
    r.look(back + 5 * MIN, &[timer("a.timer", T0 + 10 * DAY)]);
    assert!(r.said.is_empty(), "{:?}", r.said);
    // a laptop asleep every night never watches a daily job long enough,
    // even one whose rhythm it learned while it stayed on
    let mut r = rig("sleep");
    run_timer(&mut r, "b.timer", DAY, T0, T0 + 10 * DAY, i64::MAX);
    for day in 11..40 {
        for i in 0..96 {
            r.look(
                T0 + day * DAY + i * 5 * MIN,
                &[timer("b.timer", T0 + 9 * DAY)],
            );
        }
    }
    assert!(r.said.is_empty(), "{:?}", r.said);
}

#[test]
fn a_clock_jump_does_not_alarm() {
    let mut r = rig("jump");
    run_timer(&mut r, "a.timer", HOUR, T0, T0 + 10 * DAY, i64::MAX);
    let ahead = T0 + 400 * DAY;
    r.look(ahead, &[timer("a.timer", T0 + 10 * DAY)]);
    r.look(T0 + 10 * DAY, &[timer("a.timer", T0 + 10 * DAY)]);
    r.look(T0 + 10 * DAY + 5 * MIN, &[timer("a.timer", T0 + 10 * DAY)]);
    assert!(r.said.is_empty(), "{:?}", r.said);
}

#[test]
fn a_removed_or_disabled_timer_does_not_alarm_and_ends_its_incident() {
    let mut r = rig("removed");
    let stops = T0 + 10 * DAY;
    run_timer(&mut r, "a.timer", HOUR, T0, stops, stops);
    // disabled before it is late: nothing, however long
    let off = TimerState {
        watched: false,
        ..timer("a.timer", stops)
    };
    for i in 0..2000 {
        r.look(stops + i * 5 * MIN, std::slice::from_ref(&off));
    }
    assert!(r.said.is_empty(), "{:?}", r.said);

    let mut r = rig("removed-late");
    run_timer(&mut r, "a.timer", HOUR, T0, stops + DAY, stops);
    assert_eq!(r.said, vec!["job_silent a.timer over"]);
    for i in 0..3 {
        r.look(stops + DAY + i * 5 * MIN, &[]);
    }
    assert_eq!(r.said.last().unwrap(), "job_silent a.timer cleared");
    assert_eq!(r.open("timer_missed"), 0);
}

#[test]
fn a_lost_first_report_of_a_silent_job_is_made_good_by_the_reminder() {
    let mut r = rig("lost-job");
    let stops = T0 + 10 * DAY;
    run_timer(&mut r, "a.timer", HOUR, T0, stops + 12 * HOUR, stops);
    assert_eq!(r.said.len(), 1);
    // Kora never got it
    std::fs::create_dir_all(r.dir.join("other")).unwrap();
    let cfg = EngineCfg {
        ns: "real",
        window_ms: 30 * MIN,
        cross_min_devices: 2,
    };
    r.kora = Engine::open(
        cfg,
        Store::open(&r.dir.join("other")).unwrap(),
        Planner::starter().unwrap(),
    );
    run_timer(
        &mut r,
        "a.timer",
        HOUR,
        stops + 12 * HOUR,
        stops + 2 * DAY,
        stops,
    );
    assert_eq!(r.open("timer_missed"), 1);
    assert_eq!(r.kora.would_haves().count(), 1);
}

#[test]
fn a_stopped_or_failed_timer_is_a_job_that_stopped() {
    let mut r = rig("stopped");
    let stops = T0 + 10 * DAY;
    run_timer(&mut r, "a.timer", HOUR, T0, stops, stops);
    // `systemctl stop`: still enabled, not running, last run forgotten
    let stopped = TimerState {
        running: false,
        every_s: None,
        last_run_ms: None,
        ..timer("a.timer", stops)
    };
    for i in 0..600 {
        r.look(stops + i * 5 * MIN, std::slice::from_ref(&stopped));
    }
    assert!(
        r.said.iter().all(|s| s == "job_silent a.timer over") && !r.said.is_empty(),
        "{:?}",
        r.said
    );
    assert_eq!(r.open("timer_missed"), 1);
    assert!(
        r.sent
            .iter()
            .all(|e| e.message.contains("enabled but not running"))
    );
}

#[test]
fn a_timer_that_ran_once_and_is_inactive_never_alarms() {
    let mut r = rig("once");
    let done = TimerState {
        running: false,
        every_s: None,
        ..timer("once.timer", T0)
    };
    for i in 0..(30 * 288) {
        r.look(T0 + i * 5 * MIN, std::slice::from_ref(&done));
    }
    assert!(r.said.is_empty(), "{:?}", r.said);
}

#[test]
fn timer_names_are_scrubbed() {
    let mut r = rig("scrub");
    let stops = T0 + 10 * DAY;
    run_timer(
        &mut r,
        "sync-192.0.2.7.timer",
        HOUR,
        T0,
        stops + 2 * DAY,
        stops,
    );
    assert!(!r.sent.is_empty());
    for e in &r.sent {
        let subject = e.field("subject").unwrap();
        assert!(subject.ends_with(".timer"), "{subject}");
        for text in [subject, e.unit.as_deref().unwrap(), e.message.as_str()] {
            assert!(!text.contains("192.0.2.7"), "{text}");
        }
    }
    assert_eq!(r.open("timer_missed"), 1);
}

/// A `systemctl` in the rig's folder whose timer `show` fails while `broken`
/// lies beside it, and which counts those calls; and a collector using it.
fn failing_systemctl(r: &Rig) -> Systemd {
    let fake = r.dir.join("systemctl");
    std::os::unix::fs::symlink(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-systemctl-timers"),
        &fake,
    )
    .unwrap();
    std::fs::write(r.dir.join("broken"), "").unwrap();
    Systemd::new(
        fake.to_str().unwrap().into(),
        Duration::from_secs(30),
        3,
        Duration::from_secs(600),
    )
    .with_inventory(r.units.clone())
}

fn timer_calls(r: &Rig) -> usize {
    std::fs::read_to_string(r.dir.join("calls"))
        .unwrap_or_default()
        .lines()
        .count()
}

/// Poll the collector, tick the pipeline and beat, every 15 minutes: the
/// furthest apart beats that still count as the device reporting.
fn run_collector(r: &mut Rig, p: &mut Systemd, from: i64, to: i64) {
    let mut t = from;
    while t < to {
        r.beat(t);
        let mut events = Vec::new();
        p.poll("DV-0", t, &mut events).unwrap();
        for e in events {
            r.feed(e);
        }
        let outs = r.p.tick(t);
        r.take(outs, t);
        t += 15 * MIN;
    }
}

#[test]
fn timers_that_cannot_be_read_are_not_retried_every_poll() {
    let r = rig("retry");
    let mut p = failing_systemctl(&r);
    let mut out = Vec::new();
    // half an hour of polls
    for i in 0..60 {
        p.poll("DV-0", T0 + i * 30_000, &mut out).unwrap();
    }
    assert_eq!(timer_calls(&r), 3, "every five minutes, then hourly");
    assert!(p.degraded().unwrap().contains("cannot read the timers"));
    assert_eq!(r.units.timers_unread(), Some(true));
    std::fs::remove_file(r.dir.join("broken")).unwrap();
    for i in 60..200 {
        p.poll("DV-0", T0 + i * 30_000, &mut out).unwrap();
    }
    assert_eq!(p.degraded(), None);
    assert_eq!(r.units.timers_unread(), Some(false));
}

#[test]
fn unreadable_timers_show_in_kora_and_keep_silent_jobs_open() {
    let mut r = rig("unread");
    let stops = T0 + 10 * DAY;
    let broke = stops + 12 * HOUR;
    run_timer(&mut r, "a.timer", HOUR, T0, broke, stops);
    assert_eq!(r.open("timer_missed"), 1);
    let mut p = failing_systemctl(&r);
    // two days: well over the 36 hours that would close it
    run_collector(&mut r, &mut p, broke, broke + 2 * DAY);
    assert_eq!(r.open("timers_unread"), 1);
    assert_eq!(r.incidents("timers_unread")[0].would_haves.len(), 1);
    assert_eq!(r.open("timer_missed"), 1, "not closed while unread");
    std::fs::remove_file(r.dir.join("broken")).unwrap();
    run_collector(&mut r, &mut p, broke + 2 * DAY, broke + 4 * DAY);
    assert_eq!(r.open("timers_unread"), 0);
    assert_eq!(r.open("timer_missed"), 1, "reminded again");
    // the same beats do close it once nothing reminds
    r.lose_state();
    for i in 0..200 {
        r.beat(broke + 4 * DAY + i * 15 * MIN);
    }
    assert_eq!(r.open("timer_missed"), 0);
}

#[test]
fn a_clock_that_was_ahead_does_not_hold_back_reminders_or_a_new_report() {
    let mut r = rig("ahead");
    let ahead = T0 + 10 * DAY;
    r.disk(ahead, "/", 99.0);
    r.disk(ahead + 5 * MIN, "/", 99.0);
    // set back: the reminder does not wait for the clock to catch up
    r.disk(T0, "/", 99.0);
    assert_eq!(r.said, vec!["disk_full / over"; 2]);
    // cleared while ahead again, then set back: a refill is planned
    r.disk(ahead + 10 * MIN, "/", 40.0);
    r.disk(ahead + 15 * MIN, "/", 40.0);
    assert_eq!(r.said.last().unwrap(), "disk_full / cleared");
    r.disk(T0 + 5 * MIN, "/", 99.0);
    r.disk(T0 + 10 * MIN, "/", 99.0);
    assert_eq!(r.local, vec!["disk_full".to_string(); 2]);
}

#[test]
fn a_mount_that_is_scrubbed_is_never_sent_raw_or_hashed() {
    let raw = "/mnt/192.0.2.7";
    let mut r = rig("hidden");
    std::fs::create_dir_all(r.dir.join("proc/self")).unwrap();
    std::fs::write(
        r.dir.join("proc/self/mountinfo"),
        format!("1 0 8:1 / {raw} rw - ext4 /dev/sdX1 rw\n"),
    )
    .unwrap();
    let mut metrics = Metrics::new(
        r.dir.join("proc"),
        r.dir.join("sys"),
        Duration::from_secs(60),
        Duration::from_secs(300),
        85.0,
    )
    .with_statvfs(nearly_full);
    for i in 0..2 {
        let mut events = Vec::new();
        metrics.poll("DV-0", T0 + i * 5 * MIN, &mut events).unwrap();
        for e in events {
            r.feed(e);
        }
    }
    assert_eq!(r.open("disk_full"), 1);
    assert!(!r.plans.is_empty());
    let mut sent = r.plans.clone();
    sent.extend(r.sent.iter().map(|e| serde_json::to_string(e).unwrap()));
    assert!(sent.iter().any(|s| s.contains("<ip4:")), "{sent:?}");
    let hash = kora_core::hash::id("mnt-", &[raw]);
    let digits = hash.trim_start_matches("mnt-");
    for s in &sent {
        assert!(!s.contains("192.0.2.7") && !s.contains(digits), "{s}");
    }
}

#[test]
fn timers_are_read_from_systemctl_show() {
    assert_eq!(parse_utc_stamp("Thu 1970-01-01 00:00:01 UTC"), Some(1000));
    assert_eq!(parse_utc_stamp("Fri 2027-01-15 08:00:00 UTC"), Some(T0));
    for bad in ["", "n/a", "Fri 2027-01-15 08:00:00 CET"] {
        assert_eq!(parse_utc_stamp(bad), None, "{bad}");
    }
    let t = parse_timers(
        "Id=restic.timer\nActiveState=active\nUnitFileState=enabled\n\
         Unit=backup-home.service\nLastTriggerUSec=Fri 2027-01-15 08:00:00 UTC\n\n\
         Id=old.timer\nActiveState=inactive\nUnitFileState=disabled\n\
         Unit=old.service\nLastTriggerUSec=\n\n\
         Id=run-1.timer\nActiveState=active\nUnitFileState=transient\n",
    );
    let got: Vec<(&str, bool, Option<i64>)> = t
        .iter()
        .map(|x| (x.unit.as_str(), x.watched, x.last_run_ms))
        .collect();
    assert_eq!(
        got,
        vec![
            ("restic.timer", true, Some(T0)),
            ("old.timer", false, None),
            ("run-1.timer", false, None),
        ]
    );
    // an enabled timer that is stopped or failed is still watched; a masked
    // or disabled one is not
    let t2 = parse_timers(
        "Id=a.timer\nActiveState=failed\nUnitFileState=enabled\n\n\
         Id=b.timer\nActiveState=inactive\nUnitFileState=enabled\n\n\
         Id=c.timer\nActiveState=inactive\nUnitFileState=masked\n",
    );
    let got: Vec<(bool, bool)> = t2.iter().map(|x| (x.watched, x.running)).collect();
    assert_eq!(got, vec![(true, false), (true, false), (false, false)]);
    // a backup whose timer does not say so is reported as the job
    assert_eq!(t[0].report_as(), "backup-home.service");
}

#[test]
fn a_short_timer_says_how_often_it_fires() {
    let every = |lines: &str| {
        let text = format!(
            "Id=a.timer\nActiveState=active\nUnitFileState=enabled\nUnit=a.service\n{lines}"
        );
        parse_timers(&text)[0].every_s
    };
    let cal = |spec: &str| {
        every(&format!(
            "TimersCalendar={{ OnCalendar={spec} ; next_elapse=(null) }}\n"
        ))
    };
    assert_eq!(cal("*-*-* *:*:00"), Some(60));
    assert_eq!(cal("*-*-* 04..23:*:00"), Some(60));
    assert_eq!(cal("Mon..Fri *-*-* *:00/5:00"), Some(300));
    assert_eq!(
        cal("*-*-* *:00,05,10,15,20,25,30,35,40,45,50,55:00"),
        Some(300)
    );
    for slow in [
        "*-*-* *:00/10:00",
        "*-*-* *:07,37:00",
        "*-*-* *:00:00",
        "*-*-* 03:00:00",
        "Mon *-*-* 00:00:00",
    ] {
        assert_eq!(cal(slow), None, "{slow}");
    }
    // one fast line among slow ones counts
    assert_eq!(
        every(
            "TimersCalendar={ OnCalendar=*-*-* 03:00:00 ; next_elapse=(null) }\n\
             TimersCalendar={ OnCalendar=*-*-* 00..02:*:00 ; next_elapse=(null) }\n"
        ),
        Some(60)
    );
    let mono = |key: &str, span: &str| {
        every(&format!(
            "TimersMonotonic={{ {key}={span} ; next_elapse=1min }}\n"
        ))
    };
    assert_eq!(mono("OnUnitActiveUSec", "1min 30s"), Some(90));
    assert_eq!(mono("OnUnitInactiveUSec", "5min"), Some(300));
    assert_eq!(mono("OnUnitActiveUSec", "1d"), None);
    assert_eq!(mono("OnBootUSec", "1min"), None, "not a period");
}

#[test]
fn a_failed_job_of_a_short_timer_carries_its_period() {
    let mut r = rig("short-timer");
    let mut fast = timer("fetch.timer", T0);
    fast.every_s = Some(60);
    r.units
        .set_timers(vec![fast, timer("nightly.timer", T0)], T0);
    let mut said = |unit: &str, forged: bool| {
        let mut e = Event::new(
            "DV-0",
            Source::Systemd,
            T0,
            Severity::Warning,
            "Failed with result 'exit-code'.",
        )
        .with_unit(unit);
        if forged {
            e = e.with_field("timer_every_s", "60");
        }
        r.p.process(e, T0)
            .into_iter()
            .find_map(|o| match o {
                Out::Event(e) => Some(e.field("timer_every_s").map(str::to_string)),
                _ => None,
            })
            .expect("the line is sent")
    };
    assert_eq!(said("fetch.service", false).as_deref(), Some("60"));
    assert_eq!(said("nightly.service", true), None);
}
