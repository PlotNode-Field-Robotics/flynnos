//! FT-1558 and FT-1562: every detector and level event the Tentacle can
//! send is matched by a playbook, or listed here as ignored on purpose with
//! the reason; and every detector a playbook asks for is really made.
//! Synthetic data only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kora_core::planner::PlanContext;
use kora_core::playbook::Match;
use kora_core::{Event, Planner, Severity, Source};
use tentacle::collectors::docker::parse_event;

/// Detectors no code makes and no playbook may rely on until one does.
/// kora-core has `HourlyRate` (`rate`) and `Cusum` (`change`), but nothing
/// feeds them and no playbook asks for them (FT-1562).
const NOT_WIRED: &[&str] = &["rate", "change"];

/// Why an event is meant to have no playbook.
enum Want {
    Playbook(&'static str),
    Ignored(&'static str),
}
use Want::{Ignored, Playbook};

struct Signal {
    source: Source,
    severity: Severity,
    message: &'static str,
    unit: Option<&'static str>,
    container: Option<&'static str>,
    fields: &'static [(&'static str, &'static str)],
    roles: &'static [&'static str],
    want: Want,
}

fn s(source: Source, severity: Severity, message: &'static str, want: Want) -> Signal {
    Signal {
        source,
        severity,
        message,
        unit: None,
        container: None,
        fields: &[],
        roles: &[],
        want,
    }
}

impl Signal {
    fn with(mut self, fields: &'static [(&'static str, &'static str)]) -> Signal {
        self.fields = fields;
        self
    }
    fn unit(mut self, u: &'static str) -> Signal {
        self.unit = Some(u);
        self
    }
}

fn signals() -> Vec<Signal> {
    use Severity::{Critical, Error, Info, Notice, Warning};
    use Source::{App, Metrics, Network, Packages, Smart, Systemd, Udev};
    let mut all = docker_signals();
    all.extend([
        // the agent's own reports about an order from Kora, and about
        // sending to her
        s(
            App,
            Warning,
            "order o-1 not run: 2 tentacle-act runs already in flight",
            Ignored("about Kora's own order; she sees that no result came"),
        ),
        s(
            App,
            Error,
            "order o-1 failed or was refused: x",
            Ignored("the result of Kora's own order, which she records"),
        ),
        s(
            App,
            Error,
            "spool: x",
            Ignored("no playbook yet: the spool cannot be written"),
        ),
        s(
            App,
            Error,
            "Kora refused a heartbeat and it was discarded: x",
            Ignored("a bug to fix in code, not a thing to do on a device"),
        ),
        s(
            App,
            Warning,
            "Kora refused the batch: this device's clock and Kora's are too far apart; check the time (NTP). The spool is kept",
            Ignored("no playbook: nothing from the device arrives until the clock is right"),
        ),
        s(
            App,
            Error,
            "holding event/journal items in the spool: Kora refused 5 in a row. They are tried again now and then: x",
            Ignored("a bug to fix in code; Kora's health view shows what is held"),
        ),
        s(
            App,
            Warning,
            "Kora does not take this device yet (pending); keeping the spool",
            Ignored("waits for the owner to accept the device"),
        ),
        s(
            App,
            Error,
            "Kora refused a one-item batch as too large (9 bytes); the item was dropped",
            Ignored("a bug to fix in code"),
        ),
        s(
            Metrics,
            Error,
            "memory pressure is critical",
            Ignored("the pipeline reports sustained critical pressure as memory_short"),
        )
        .with(&[("check", "memory_pressure"), ("os", "macos")]),
        s(
            Metrics,
            Warning,
            "cannot read the timers: a stopped job will not be noticed",
            Playbook("timers_unread"),
        )
        .with(&[("condition", "timers_unread"), ("state", "over")]),
        s(
            Metrics,
            Notice,
            "the timers are read again",
            Ignored("ends timers_unread"),
        )
        .with(&[("condition", "timers_unread"), ("state", "cleared")]),
        s(
            App,
            Warning,
            "supervisor issue added: x (system)",
            Ignored("no playbook yet (Home Assistant Supervisor)"),
        ),
    ]);
    all.extend([
        // detectors
        s(
            Metrics,
            Notice,
            "new template t-1: x",
            Playbook("new_template"),
        )
        .with(&[("detector", "new_template")]),
        s(
            Metrics,
            Warning,
            "trend disk",
            Playbook("disk_filling_trend"),
        )
        .with(&[("detector", "trend"), ("metric", "disk_used_pct")]),
        s(
            Metrics,
            Warning,
            "trend memory",
            Playbook("memory_leak_trend"),
        )
        .with(&[("detector", "trend"), ("metric", "mem_used_pct")]),
        s(
            Metrics,
            Info,
            "trend history restarted",
            Ignored("a note that explains a missing trend"),
        )
        .with(&[("detector", "trend_history")]),
        s(
            Metrics,
            Warning,
            "silence: x.timer quiet",
            Playbook("timer_missed"),
        )
        .with(&[("detector", "silence")])
        .unit("x.timer"),
        s(
            Metrics,
            Warning,
            "silence: x-backup.timer quiet",
            Playbook("backup_silent"),
        )
        .with(&[("detector", "silence")])
        .unit("x-backup.timer"),
        // conditions
        s(
            Metrics,
            Warning,
            "disk / is 91% full",
            Playbook("disk_full"),
        )
        .with(&[("condition", "disk_full"), ("state", "over")]),
        s(Metrics, Warning, "memory short", Playbook("memory_short")).with(&[
            ("condition", "memory_short"),
            ("state", "over"),
            ("detector", "memory_floor"),
        ]),
        s(
            Metrics,
            Notice,
            "disk / is back under 87% full",
            Ignored("ends disk_full"),
        )
        .with(&[("condition", "disk_full"), ("state", "cleared")]),
        s(
            Metrics,
            Notice,
            "memory is no longer short",
            Ignored("ends memory_short"),
        )
        .with(&[("condition", "memory_short"), ("state", "cleared")]),
        s(
            Metrics,
            Notice,
            "x.timer ran again",
            Ignored("ends job_silent"),
        )
        .with(&[("condition", "job_silent"), ("state", "cleared")])
        .unit("x.timer"),
        // level events
        s(
            Metrics,
            Warning,
            "temperature temp_cpu is 90C, above 85C",
            Ignored("a hot sensor alone does nothing; the kernel's throttling line has a playbook"),
        ),
        s(
            Metrics,
            Warning,
            "memory pressure is warn",
            Ignored("the pipeline reports sustained critical pressure as memory_short"),
        )
        .with(&[("check", "memory_pressure"), ("os", "macos")]),
        s(
            Metrics,
            Warning,
            "thermal limit: CPU speed limited to 70%",
            Ignored("a Mac slows itself and recovers; nothing to do"),
        )
        .with(&[("check", "thermal"), ("os", "macos")]),
        s(
            Metrics,
            Warning,
            "battery needs service: x",
            Playbook("mac_battery_service"),
        )
        .with(&[("os", "macos"), ("check", "battery"), ("service", "yes")]),
        s(
            Metrics,
            Warning,
            "firmware reports undervoltage now",
            Playbook("pi_throttled"),
        )
        .with(&[("pi", "get_throttled")]),
        s(
            App,
            Warning,
            "spool at 90% full",
            Playbook("spool_near_full"),
        ),
        s(
            App,
            Critical,
            "spool over its hard ceiling: 1 items dropped",
            Ignored("Critical: Kora's critical-line notice records it"),
        ),
        s(
            App,
            Warning,
            "pipeline queue full: 3 events lost",
            Ignored("a count of lost lines; the collector budgets are the fix"),
        ),
        s(
            App,
            Error,
            "collector kmsg stalled: x",
            Playbook("collector_stalled"),
        ),
        s(
            App,
            Error,
            "jellyfin http check failed: x",
            Playbook("jellyfin_down"),
        ),
        s(
            App,
            Critical,
            "vpn check failed: x",
            Playbook("vpn_down_qbittorrent"),
        ),
        s(
            Network,
            Error,
            "gateway probe failed: no answer",
            Ignored("no playbook yet: it is counted in the unexplained digest"),
        ),
        // the agent's own trouble (FT-1577, FT-1578, FT-1582)
        s(
            App,
            Warning,
            "the spool file was damaged: 1 lines were skipped; a copy is kept as spool.jsonl.damaged for 30 days",
            Ignored("nothing to do on the device; the copy is there to look at"),
        ),
        s(
            App,
            Error,
            "collector spool stalled: cannot be written",
            Playbook("collector_stalled"),
        )
        .with(&[("component", "tentacle"), ("collector", "spool")]),
        s(
            App,
            Warning,
            "the spool could not be written for 9 s; reading the logs was paused (0 of the Tentacle's own items lost)",
            Ignored("said once it is over; nothing is left to do on the device"),
        ),
        s(
            App,
            Error,
            "the push thread panicked and is started again",
            Ignored("a bug to fix in code; the thread is already started again"),
        ),
        s(
            App,
            Error,
            "collector x panicked and is started again",
            Ignored("a bug to fix in code; the collector is already started again"),
        )
        .with(&[("component", "tentacle"), ("collector", "x")]),
        s(
            Network,
            Error,
            "dns probe failed for example.test",
            Playbook("dns_failing"),
        ),
        s(
            Network,
            Warning,
            "clock offset 900ms exceeds 500ms",
            Playbook("clock_drift"),
        ),
        s(
            Network,
            Warning,
            "clock is not synchronized",
            Ignored("normal for minutes after a boot; a large offset has a playbook"),
        ),
        s(
            Systemd,
            Error,
            "Failed with result 'exit-code'.",
            Playbook("unit_failed"),
        )
        .unit("x.service"),
        s(
            Systemd,
            Warning,
            "restart loop: 5 restarts in 600s",
            Playbook("restart_loop"),
        )
        .unit("x.service"),
        s(
            Systemd,
            Warning,
            "launchd job x is not loaded",
            Ignored("no playbook yet: a job that was unloaded on purpose looks the same"),
        )
        .with(&[("os", "macos")]),
        s(
            Systemd,
            Error,
            "launchd job x restarted",
            Playbook("mac_launchd_crash_loop"),
        )
        .with(&[
            ("os", "macos"),
            ("check", "launchd"),
            ("state", "crash_loop"),
        ]),
        s(
            Packages,
            Warning,
            "macOS security setting x is off",
            Playbook("mac_posture_off"),
        )
        .with(&[("os", "macos"), ("check", "posture"), ("state", "off")]),
        s(
            Smart,
            Error,
            "the Mac's disk SMART status is Failing",
            Playbook("mac_smart_failing"),
        )
        .with(&[("os", "macos"), ("check", "diskutil"), ("smart", "Failing")]),
        s(
            Smart,
            Critical,
            "Device: /dev/sda, SMART overall-health self-assessment test result: FAILED",
            Ignored("Critical: Kora's critical-line notice records it"),
        ),
        s(
            Smart,
            Warning,
            "Device: /dev/sda, SMART Prefailure Attribute: 5 changed from 100 to 90",
            Playbook("smart_worsening"),
        ),
        s(
            Smart,
            Warning,
            "smartctl cannot check the drives: /dev/sda: Permission denied",
            Playbook("smart_unreadable"),
        )
        .with(&[("standing", "smartctl"), ("state", "waiting")]),
        s(
            Packages,
            Warning,
            "this device can't check for updates (apt-get failed)",
            Playbook("updates_check_broken"),
        )
        .with(&[("standing", "updates_check"), ("state", "waiting")]),
        s(
            Packages,
            Warning,
            "2 security updates pending",
            Playbook("security_updates_waiting"),
        ),
        s(
            Packages,
            Notice,
            "1 packages have been kept back",
            Playbook("held_packages"),
        ),
        s(
            Packages,
            Warning,
            "*** System restart required ***",
            Playbook("reboot_needed"),
        ),
        s(
            Packages,
            Error,
            "dpkg was interrupted, you must manually run 'dpkg --configure -a' to correct the problem.",
            Playbook("dpkg_interrupted"),
        ),
        s(
            Udev,
            Warning,
            "remove block sda",
            Ignored("unplugging is normal; a drop that hurts shows in the kernel log"),
        ),
        s(
            App,
            Warning,
            "app x is in the error state",
            Ignored("no playbook yet (Home Assistant apps)"),
        ),
        s(
            App,
            Warning,
            "supervisor unhealthy: x",
            Ignored("no playbook yet (Home Assistant Supervisor)"),
        ),
        s(
            App,
            Warning,
            "no backup in 9 days",
            Ignored("no playbook yet (Home Assistant backups)"),
        ),
    ]);
    all
}

/// Docker's level events, made by the collector's own parser.
fn docker_signals() -> Vec<Signal> {
    [
        (
            r#""oom""#,
            "",
            Ignored("the kernel's out-of-memory line has oom_kill, and a die follows"),
        ),
        (r#""die""#, r#","exitCode":"137""#, Playbook("container_died")),
        (
            r#""restart""#,
            "",
            Ignored("a restart that comes back is fine; a die or unhealthy has a playbook"),
        ),
        (
            r#""health_status: unhealthy""#,
            "",
            Playbook("container_unhealthy"),
        ),
    ]
    .into_iter()
    .map(|(action, extra, want)| {
        let line = format!(
            r#"{{"Type":"container","Action":{action},"Actor":{{"Attributes":{{"name":"x"{extra}}}}},"time":1}}"#
        );
        let e = parse_event("DV-0", line.as_bytes()).unwrap();
        assert!(e.severity >= Severity::Warning, "{}", e.message);
        let message: &'static str = e.message.leak();
        let mut sig = s(e.source, e.severity, message, want);
        sig.container = Some("x");
        sig
    })
    .collect()
}

/// How many times each source file names a level that is Warning or worse.
/// A new one fails here: add the signal it makes to the table above, with
/// its playbook or the reason it has none, then raise the count. (Some are
/// not events of their own: reading a log line's level, ordering, tests of
/// a level.)
const LEVELS: &[(&str, usize)] = &[
    ("agent.rs", 12),
    ("collectors/apps.rs", 3),
    ("collectors/docker.rs", 4),
    ("collectors/journal.rs", 14),
    ("collectors/mac_metrics.rs", 3),
    ("collectors/mac_power.rs", 1),
    ("collectors/mac_system.rs", 4),
    ("collectors/metrics.rs", 1),
    ("collectors/mod.rs", 1),
    ("collectors/network.rs", 4),
    ("collectors/oslog.rs", 6),
    ("collectors/packages.rs", 5),
    ("collectors/pi.rs", 2),
    ("collectors/quiet.rs", 2),
    ("collectors/rollup.rs", 2),
    ("collectors/smart.rs", 4),
    ("collectors/supervisor.rs", 4),
    ("collectors/systemd.rs", 2),
    ("collectors/udev.rs", 1),
    ("conditions.rs", 6),
    ("push.rs", 9),
    ("spool.rs", 2),
];

#[test]
fn a_new_level_event_cannot_be_added_without_a_signal() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut got = BTreeMap::new();
    count_levels(&src, &src, &mut got);
    let want: BTreeMap<String, usize> = LEVELS.iter().map(|(f, n)| (f.to_string(), *n)).collect();
    assert_eq!(got, want);
}

fn count_levels(root: &Path, dir: &Path, out: &mut BTreeMap<String, usize>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            count_levels(root, &path, out);
            continue;
        }
        if path.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let code = text.split("\n#[cfg(test)]\nmod ").next().unwrap();
        let lines = code.lines().filter(|l| !l.trim_start().starts_with("//"));
        let mut n = 0;
        for line in lines {
            // importing the levels would hide them from this count
            assert!(
                !(line.trim_start().starts_with("use ") && line.contains("Severity::")),
                "{}: {line}",
                path.display()
            );
            n += ["Warning", "Error", "Critical"]
                .iter()
                .map(|l| line.matches(&format!("Severity::{l}")).count())
                .sum::<usize>();
        }
        if n > 0 {
            let name = path.strip_prefix(root).unwrap().to_string_lossy();
            out.insert(name.into_owned(), n);
        }
    }
}

#[test]
fn every_signal_has_a_playbook_or_a_reason() {
    let p = Planner::starter().unwrap();
    for sig in signals() {
        let mut e = Event::new("DV-0", sig.source, 1, sig.severity, sig.message);
        for (k, v) in sig.fields {
            e = e.with_field(*k, *v);
        }
        if let Some(u) = sig.unit {
            e = e.with_unit(u);
        }
        if let Some(c) = sig.container {
            e = e.with_container(c);
        }
        let ctx = PlanContext {
            now_ms: 1,
            roles: sig.roles.iter().map(|r| r.to_string()).collect(),
            ..PlanContext::default()
        };
        let hits = p.matching(&e, &ctx);
        match sig.want {
            Playbook(id) => assert!(hits.contains(&id), "{}: {hits:?}", sig.message),
            Ignored(why) => {
                assert!(!why.is_empty());
                assert!(hits.is_empty(), "{} is not ignored: {hits:?}", sig.message);
            }
        }
    }
}

/// Every `.rs` text under `dir`.
fn sources(dir: &Path, out: &mut String) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
}

/// The detector names the Tentacle's source makes: written as a field, or
/// built from a kora-core `Finding`.
fn made_detectors() -> BTreeSet<String> {
    let mut text = String::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut text,
    );
    let mut made: BTreeSet<String> = text
        .split("with_field(\"detector\", \"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_string)
        .collect();
    for (variant, name) in [
        ("NewTemplate", "new_template"),
        ("Rate", "rate"),
        ("Silent", "silence"),
        ("Trend", "trend"),
        ("Change", "change"),
    ] {
        if text.contains(&format!("Finding::{variant}")) {
            made.insert(name.to_string());
        }
    }
    made
}

fn detectors_asked(m: &Match, out: &mut BTreeSet<String>) {
    out.extend(m.fields.get("detector").cloned());
    for a in &m.any {
        detectors_asked(a, out);
    }
}

#[test]
fn detectors_made_and_asked_for_agree() {
    let made = made_detectors();
    let listed: BTreeSet<String> = signals()
        .iter()
        .flat_map(|s| s.fields)
        .filter(|(k, _)| *k == "detector")
        .map(|(_, v)| (*v).to_string())
        .collect();
    assert_eq!(made, listed, "every detector made is in the table above");
    let mut asked = BTreeSet::new();
    for pb in Planner::starter().unwrap().playbooks() {
        detectors_asked(&pb.matcher, &mut asked);
    }
    for d in &asked {
        assert!(
            made.contains(d) || NOT_WIRED.contains(&d.as_str()),
            "a playbook asks for detector={d} and nothing makes it"
        );
    }
    for d in NOT_WIRED {
        assert!(!made.contains(*d), "{d} is wired now: take it off the list");
    }
}
