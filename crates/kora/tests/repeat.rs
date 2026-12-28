//! FT-1393 inside Kora: a unit that stays failed is said once a day, and
//! that word is a sighting, not a new try. Synthetic data only.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::wire::{Severity, Source};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const DAY: i64 = 24 * 60 * MIN;
const UNIT: &str = "pg-web.service";

struct Dir;

impl DeviceDirectory for Dir {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        Some(DeviceInfo {
            id: id.into(),
            name: "bench".into(),
            ready: true,
        })
    }
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kora-repeat-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn open(dir: &Path, now: i64) -> Kora {
    let cfg = KoraConfig {
        enabled: true,
        ..KoraConfig::default()
    };
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    Kora::open(
        cfg,
        dir,
        Arc::new(Dir),
        Arc::new(kora::store::utc_day),
        log,
        now,
    )
    .unwrap()
}

/// The Tentacle's poll saying the unit, failed since `since`, at `now`.
fn say(kora: &Kora, since: i64, now: i64, again: bool) {
    let mut e = Event::new(
        "DV-4",
        Source::Systemd,
        now,
        Severity::Error,
        "Failed with result 'exit-code'.",
    )
    .with_unit(UNIT)
    .with_field("seen_by", "systemctl")
    .with_field("failed_since_ms", since.to_string());
    if again {
        e = e.with_field("again", "yes");
    }
    kora.with_real_mut(|k| {
        k.close_stale(now);
        k.process(&e, now);
        k.close_stale(now + 40 * MIN);
    });
}

/// Every unit_failed would-have, by id.
fn plans(kora: &Kora) -> Vec<String> {
    kora.with_real(|k| {
        k.would_haves()
            .filter(|w| w.plan.playbook == "unit_failed")
            .map(|w| w.plan.id.clone())
            .collect()
    })
}

/// When the unit's row was last seen.
fn row_seen(kora: &Kora, wh: &str) -> Option<i64> {
    kora.with_real(|k| k.seen_of(wh).map(|(_, last)| last))
}

#[test]
fn ten_days_of_one_failure_make_one_plan_and_the_row_stays() {
    let dir = tmp("ten");
    let mut kora = open(&dir, T0);
    say(&kora, T0, T0 + 20_000, false);
    let first = plans(&kora);
    assert_eq!(first.len(), 1);
    for day in 1..=10 {
        if day == 5 {
            kora.with_real_mut(|k| k.flush()).unwrap();
            drop(kora);
            kora = open(&dir, T0 + day * DAY);
        }
        say(&kora, T0, T0 + day * DAY, true);
        assert_eq!(plans(&kora), first, "day {day}");
        assert_eq!(row_seen(&kora, &first[0]), Some(T0 + day * DAY));
    }
    // it recovered and failed again: planned again, once
    let second = T0 + 11 * DAY;
    say(&kora, second, second + 20_000, false);
    let now = plans(&kora);
    assert_eq!(
        kora.with_real(|k| k
            .would_haves()
            .filter(|w| w.plan.playbook == "unit_failed")
            .map(|w| w.plan.attempt)
            .max()),
        Some(2),
        "{now:?}"
    );
    say(&kora, second, second + DAY, true);
    assert_eq!(plans(&kora), now);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failure_that_was_escalated_is_not_started_over_by_its_repeats() {
    let dir = tmp("asked");
    let kora = open(&dir, T0);
    // it comes back until Kora asks for a person
    for n in 0..4 {
        let at = T0 + n * 60 * MIN;
        say(&kora, at, at + 20_000, false);
    }
    let asked = |kora: &Kora| {
        kora.with_real(|k| {
            k.would_haves()
                .filter(|w| w.plan.playbook == "unit_failed")
                .map(|w| (w.plan.attempt, w.plan.escalated))
                .collect::<Vec<_>>()
        })
    };
    let before = asked(&kora);
    assert!(before.iter().any(|(_, e)| *e), "{before:?}");
    let ids = plans(&kora);
    let last = T0 + 3 * 60 * MIN;
    for day in 1..=10 {
        say(&kora, last, last + day * DAY, true);
        assert_eq!(asked(&kora), before, "day {day}");
    }
    let ask = ids.last().expect("a row");
    assert_eq!(row_seen(&kora, ask), Some(last + 10 * DAY));
    let _ = std::fs::remove_dir_all(&dir);
}
