//! FT-1558 and FT-1562: a full disk, short memory and a silent job, from
//! the Tentacle's samples to Kora's incidents. Synthetic data only.

use std::path::PathBuf;

use kora::engine::{Engine, EngineCfg};
use kora::model::IncidentRecord;
use kora::store::Store;
use kora_core::{Event, Planner, Severity, Source};
use tentacle::collectors::systemd::{TimerState, UnitInventory, parse_timers, parse_utc_stamp};
use tentacle::pipeline::{Out, Pipeline, PipelineState, Settings};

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
    let dir = std::env::temp_dir().join(format!(
        "tentacle-cond-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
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
                }
                Out::WouldHave(w) => self.local.push(w.playbook),
            }
        }
        self.kora.close_stale(t);
    }

    fn feed(&mut self, e: Event) {
        let t = e.time_ms;
        let outs = self.p.process(e, t);
        self.take(outs, t);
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
    // full again later: the same incident comes back, planned again
    feed(&mut r, &[95.0, 95.0]);
    let all = r.incidents("disk_full");
    assert_eq!(all.len(), 1);
    assert!(all[0].is_open());
    assert_eq!(all[0].reopens, 1);
    assert_eq!(all[0].would_haves.len(), 2);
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
fn read_only_and_shared_mounts_never_alarm() {
    let mut r = rig("ro");
    for i in 0..5 {
        let t = T0 + i * 5 * MIN;
        r.feed(disk(t, "/media/disc", 100.0).with_field("ro", "yes"));
        r.feed(disk(t, "/", 97.0).with_field("shared_with", "/System/Volumes/Data"));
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
    let mounts = tentacle::collectors::metrics::parse_mounts(
        "/dev/loop1 /snap/core/1 squashfs ro 0 0\n\
         /dev/sr0 /media/cd iso9660 ro 0 0\n\
         overlay /var/lib/docker/overlay2/x/merged overlay rw 0 0\n\
         tmpfs /run tmpfs rw 0 0\n\
         /dev/sda1 /boot/ro ext4 ro,relatime 0 0\n\
         /dev/sda2 / ext4 rw,errors=remount-ro 0 0\n",
    );
    let got: Vec<(&str, bool)> = mounts
        .iter()
        .map(|m| (m.target.as_str(), m.read_only))
        .collect();
    assert_eq!(got, vec![("/boot/ro", true), ("/", false)]);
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
    assert_eq!(r.said, vec!["job_silent nas-backup.timer over"]);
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
    assert_eq!(r.said, vec!["job_silent fstrim.timer over"]);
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
    // a backup whose timer does not say so is reported as the job
    assert_eq!(t[0].report_as(), "backup-home.service");
}
