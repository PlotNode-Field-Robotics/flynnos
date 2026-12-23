//! FT-1377 and FT-1432: routine lines are quieted by their exact shape, and
//! every near miss is kept. Synthetic data only.

use std::path::PathBuf;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde_json::{Value, json};
use tentacle::collectors::quiet::Quiet;
use tentacle::collectors::rollup::Rollup;
use tentacle::collectors::systemd::{TimerState, UnitInventory, parse_oneshots};
use tentacle::collectors::{journal, oslog};
use tentacle::config::{Config, Platform};
use tentacle::update_quiet::TimerJobs;

fn linux_quiet() -> Quiet {
    let c = Config::parse("device = \"DV-0\"").unwrap();
    Quiet::from_config(&c.collectors.journal, false)
}

fn parse(j: Value) -> Event {
    journal::parse_line("DV-0", j.to_string().as_bytes())
        .unwrap()
        .event
}

/// A plain journal line.
fn line(ident: &str, msg: &str) -> Event {
    parse(json!({
        "MESSAGE": msg, "PRIORITY": "6", "SYSLOG_IDENTIFIER": ident,
        "_PID": "700", "_TRANSPORT": "syslog",
    }))
}

/// What PID 1 says about a unit.
fn pid1(unit: &str, msg: &str) -> Event {
    parse(json!({
        "MESSAGE": msg, "PRIORITY": "6", "SYSLOG_IDENTIFIER": "systemd",
        "_PID": "1", "_SYSTEMD_UNIT": "init.scope", "UNIT": unit,
        "_TRANSPORT": "journal",
    }))
}

/// A line of the user manager of uid 1000, about `unit` when given.
fn user_manager(unit: Option<&str>, msg: &str) -> Event {
    let mut j = json!({
        "MESSAGE": msg, "PRIORITY": "6", "SYSLOG_IDENTIFIER": "systemd",
        "_PID": "900", "_COMM": "systemd", "_UID": "1000",
        "_SYSTEMD_UNIT": "user@1000.service",
        "_SYSTEMD_USER_UNIT": "init.scope", "_TRANSPORT": "journal",
    });
    if let Some(u) = unit {
        j["USER_UNIT"] = u.into();
    }
    parse(j)
}

fn assert_quiet(q: &Quiet, events: &[Event]) {
    for e in events {
        assert!(q.drops(e), "not quieted: {}", e.message);
    }
}

fn assert_kept(q: &Quiet, events: &[Event]) {
    for e in events {
        assert!(!q.drops(e), "dropped: {}", e.message);
    }
}

#[test]
fn sudo_session_lines_for_root_are_quiet_and_the_command_stays() {
    let q = linux_quiet();
    assert_quiet(
        &q,
        &[
            line(
                "sudo",
                "pam_unix(sudo:session): session opened for user root(uid=0) by someone(uid=1000)",
            ),
            line(
                "sudo",
                "pam_unix(sudo:session): session opened for user root by (uid=1000)",
            ),
            line(
                "sudo",
                "pam_unix(sudo:session): session closed for user root",
            ),
        ],
    );
    assert_kept(
        &q,
        &[
            line(
                "sudo",
                "someone : TTY=pts/0 ; PWD=/tmp ; USER=root ; COMMAND=/usr/bin/true",
            ),
            line(
                "sudo",
                "someone : user NOT in sudoers ; COMMAND=/usr/bin/true",
            ),
            line(
                "sudo",
                "pam_unix(sudo:auth): auth could not identify password for [someone]",
            ),
            line(
                "sudo",
                "pam_unix(sudo:session): session opened for user other(uid=1001) by (uid=1000)",
            ),
            line(
                "sudo",
                "pam_unix(sudo:session): session closed for user rootkit",
            ),
            // the same text from somebody else
            line(
                "my-script",
                "pam_unix(sudo:session): session closed for user root",
            ),
        ],
    );
}

#[test]
fn login_and_cron_sessions_and_the_media_proxy_are_quiet() {
    let q = linux_quiet();
    assert_quiet(
        &q,
        &[
            line(
                "(systemd)",
                "pam_unix(systemd-user:session): session opened for user someone(uid=1000) by (uid=0)",
            ),
            line(
                "(sd-pam)",
                "pam_unix(systemd-user:session): session closed for user someone",
            ),
            line(
                "CRON",
                "pam_unix(cron:session): session opened for user root(uid=0) by (uid=0)",
            ),
            line(
                "CRON",
                "pam_unix(cron:session): session closed for user root",
            ),
            line("mpris-proxy", "Bluetooth Adapter /org/bluez/hci0 found"),
            line("mpris-proxy", "org.bluez disappeared"),
        ],
    );
    assert_kept(
        &q,
        &[
            line("CRON", "(root) CMD (/usr/local/bin/example-job)"),
            line(
                "(systemd)",
                "pam_unix(systemd-user:auth): authentication failure",
            ),
            line(
                "my-script",
                "pam_unix(cron:session): session closed for user root",
            ),
            line("mpris-proxy", "Can't register player"),
            line("other-proxy", "org.bluez disappeared"),
        ],
    );
}

#[test]
fn a_user_managers_start_up_lines_are_quiet() {
    let q = linux_quiet();
    let created = "Created slice session.slice - User Core Session Slice.";
    assert_quiet(
        &q,
        &[
            user_manager(None, "Queued start job for default target default.target."),
            user_manager(None, "Startup finished in 150ms."),
            user_manager(None, "Activating special unit exit.target..."),
            user_manager(Some("session.slice"), created),
            user_manager(
                Some("session.slice"),
                "Removed slice session.slice - User Core Session Slice.",
            ),
        ],
    );
    assert_kept(
        &q,
        &[
            user_manager(None, "Queued start job for default target rescue.target."),
            user_manager(None, "Startup finished in 1s; 2 units failed."),
            // PID 1 saying the same is about the system
            pid1("session.slice", created),
            // a service that only calls itself systemd
            parse(json!({
                "MESSAGE": "Startup finished in 150ms.", "PRIORITY": "6",
                "SYSLOG_IDENTIFIER": "systemd", "_PID": "900",
                "_SYSTEMD_UNIT": "example.service", "_TRANSPORT": "journal",
            })),
        ],
    );
}

/// The filter with a timer-run job (`example-job`) and a oneshot
/// (`example-once`) known, as the agent learns them.
fn linux_quiet_knowing_jobs() -> Quiet {
    let dir = std::env::temp_dir().join(format!("tentacle-routine-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("example-job.timer"), "[Timer]\nOnCalendar=daily\n").unwrap();
    let inventory = UnitInventory::new(60_000);
    inventory.set_oneshots(parse_oneshots(
        "Id=example-once.service\nType=oneshot\n\nId=example.service\nType=simple\n",
    ));
    linux_quiet()
        .with_timer_jobs(TimerJobs::new(vec![dir], Duration::from_secs(60)))
        .with_inventory(inventory)
}

fn ended(unit: &str) -> Event {
    pid1(unit, &format!("{unit}: Deactivated successfully."))
}

fn consumed(unit: &str) -> Event {
    pid1(
        unit,
        &format!("{unit}: Consumed 1.2s CPU time, 3.0M memory peak."),
    )
}

const UPDATER: &str = "flynnos-tentacle-fleet.service";

#[test]
fn a_units_clean_end_is_quiet_only_when_it_is_meant_to_end() {
    let q = linux_quiet_knowing_jobs();
    let run = "run-p123-i456.service";
    assert_quiet(
        &q,
        &[
            ended("example-job.service"),
            ended("example-once.service"),
            ended("example.scope"),
            ended(run),
            consumed("example.service"),
            pid1(run, "Starting run-p123-i456.service - /usr/bin/true..."),
        ],
    );
    assert_kept(
        &q,
        &[
            // a long-running daemon, and one nothing is known about
            ended("example.service"),
            ended("unknown.service"),
            ended("example.socket"),
            ended("example-job.timer"),
            // the only record of what systemd-run ran
            pid1(run, "Started run-p123-i456.service - /usr/bin/true."),
            pid1(
                "example.service",
                "example.service: Failed with result 'exit-code'.",
            ),
            pid1(
                "example.service",
                "example.service: Scheduled restart job, restart counter is at 5.",
            ),
            pid1(run, "run-p123-i456.service: Failed with result 'signal'."),
            pid1("example.service", "Started example.service - Example."),
            pid1(
                "run-nightly.service",
                "Starting run-nightly.service - Example...",
            ),
            // Kora closes the updater's incidents on these
            ended(UPDATER),
            consumed(UPDATER),
            // a drive going away
            ended("mnt-media.mount"),
            // a program that only says so
            line(
                "my-script",
                "example-job.service: Deactivated successfully.",
            ),
        ],
    );
    // Without that knowledge a job's end stays too.
    assert_kept(&linux_quiet(), &[ended("example-job.service")]);
}

fn mac_with(process: &str, category: &str, kind: &str, msg: &str) -> Event {
    let j = json!({
        "eventType": "logEvent", "eventMessage": msg, "messageType": kind,
        "processImagePath": format!("/usr/libexec/{process}"), "processID": 1,
        "subsystem": "com.apple.network.libinfo", "category": category,
        "timestamp": "2026-01-02 03:04:05.000000+0000",
    });
    oslog::parse_line("DV-0", j.to_string().as_bytes()).unwrap()
}

fn kernel(msg: &str) -> Event {
    mac_with("kernel", "", "Error", msg)
}

fn power(msg: &str) -> Event {
    mac_with("powerd", "assertions", "Default", msg)
}

const SKYWALK: &str = "progress_indicators_for_interface - nstat get ifflags and progressdigest resulted in Skywalk error, ifflags=4";
const QUIC: &str = "necp_request_quic_netstats: req quic stats, necp_client flow_registration flow_stats missing for pid 12 coreaudiod curproc 13 example";
const VM: &str = "vm: host_statistics64() count is larger than expected (actual:40 > expected:38). This is most likely a synthetic tail";
const SID: &str =
    "SID: 0x1f task: <decode: mismatch for [%p] got [SCALAR private sz:8]> buffer: 0x0";
const SEARCHPARTY: &str = "System Policy: findmydeviced(5) deny(1) file-read-data /private/var/db/searchparty/example.plist";
const RESOLVER: &str = "send failed: Invalid argument";

fn mac_rollup() -> Rollup {
    Rollup::new(oslog::quiet_rules(), false, oslog::QUIET_WINDOW_S)
}

#[test]
fn mac_chatter_is_counted() {
    let mut r = mac_rollup();
    for e in [
        kernel(SKYWALK),
        kernel(QUIC),
        kernel(VM),
        kernel(SID),
        mac_with("sshd", "si_destination_compare", "Error", RESOLVER),
        power("Process coreaudiod.200 Summary PreventUserIdleSystemSleep \"x\" 00:00:05"),
        power("Process example.201 Summary UserIsActive \"x\" 00:00:05"),
        power("Process example.202 Summary NoIdleSleepAssertion \"x\" 00:00:05"),
        kernel("Sandbox: parsecd(5) deny(1) mach-lookup com.apple.coreservices.example"),
        kernel("Sandbox: locationd(5) deny(1) user-preference-read com.apple.example"),
        kernel("System Policy: findmybeaconingd(5) deny(1) file-read-data /Library/Apple/x"),
        kernel(SEARCHPARTY),
        kernel(&format!("4 duplicate reports for {SEARCHPARTY}")),
        kernel(
            "3 duplicate reports for System Policy: UserEventAgent(5) deny(1) file-read-metadata /System/Library/x",
        ),
    ] {
        assert!(r.add(&e, 1_000), "not counted: {}", e.message);
    }
    let out = r.flush("DV-0", 400_000, false);
    for name in [
        "mac kernel network statistics",
        "mac kernel quic statistics",
        "mac kernel vm statistics size",
        "mac kernel SID task lines",
        "mac ssh resolver lines",
        "mac power assertions",
        "mac sandbox denials",
    ] {
        assert!(
            out.iter().any(|e| e.field("rollup") == Some(name)),
            "{name}"
        );
    }
    let denials = out
        .iter()
        .find(|e| e.field("rollup") == Some("mac sandbox denials"))
        .unwrap();
    for who in ["parsecd", "locationd", "findmybeaconingd", "UserEventAgent"] {
        assert!(denials.message.contains(who), "{}", denials.message);
    }
}

#[test]
fn mac_near_misses_are_sent_on_their_own() {
    let mut r = mac_rollup();
    let under = |p: &str, m: &str| mac_with(p, "", "Error", m);
    for e in [
        // another process writing the kernel's text
        under("example", SKYWALK),
        under("example", QUIC),
        under("example", VM),
        under("example", SID),
        // another failure word outside the excused part
        kernel(&format!("{SKYWALK} and the flow failed")),
        kernel(
            "necp_request_quic_netstats: req quic stats failed, necp_client flow_registration flow_stats missing for pid 12 x",
        ),
        kernel("progress_indicators_for_interface - something else resulted in Skywalk error"),
        // a fault
        mac_with("kernel", "", "Fault", SKYWALK),
        // the resolver line elsewhere
        mac_with("sshd", "another", "Error", RESOLVER),
        mac_with("example", "si_destination_compare", "Error", RESOLVER),
        mac_with(
            "sshd",
            "si_destination_compare",
            "Error",
            "send failed: Broken pipe",
        ),
        // power: another category, another verb, a failure
        mac_with(
            "powerd",
            "sleep",
            "Default",
            "Process x.1 Summary UserIsActive \"x\"",
        ),
        power("Process x.1 TimedOut PreventUserIdleSystemSleep \"x\""),
        power("Process x.1 Summary PreventUserIdleSystemSleep \"backup failed\""),
        // denials: another process, another operation, a failure
        kernel("Sandbox: example(5) deny(1) mach-lookup com.apple.coreservices.example"),
        kernel("Sandbox: parsecd(5) deny(1) network-outbound /private/x"),
        kernel("Sandbox: parsecd(5) deny(1) mach-lookup com.apple.example then failed"),
        kernel("System Policy: parsecd(5) deny(1) file-write-data /private/var/db/x"),
        // a read outside Apple's system places, the user's files included
        kernel("System Policy: findmydeviced(5) deny(1) file-read-data /Users/example/x"),
        kernel(
            "System Policy: findmydeviced(5) deny(1) file-read-data /System/Volumes/Data/Users/example/x",
        ),
        kernel("System Policy: parsecd(5) deny(1) file-read-metadata /private/x"),
        kernel("Sandbox: findmydeviced(5) deny(1) mach-lookup com.apple.example"),
        // powerd above notice
        mac_with(
            "powerd",
            "assertions",
            "Error",
            "Process x.1 Summary UserIsActive \"x\"",
        ),
    ] {
        assert!(!r.add(&e, 1_000), "swallowed: {}", e.message);
    }
}

fn dist(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("dist")
        .join(rel)
}

fn ha_config() -> Config {
    let c = Config::load(&dist("ha-app/tentacle.ha-app.toml")).unwrap();
    assert_eq!(c.platform, Platform::HaApp);
    c
}

/// A container line as Home Assistant's journal has it: error priority.
fn container(ident: &str, msg: &str) -> Event {
    parse(json!({
        "MESSAGE": msg, "PRIORITY": "3", "SYSLOG_IDENTIFIER": ident,
        "CONTAINER_NAME": ident, "_COMM": "dockerd",
        "_SYSTEMD_UNIT": "docker.service", "_PID": "700",
        "_TRANSPORT": "journal",
    }))
}

#[test]
fn ha_routine_lines_are_stored_as_info_and_failures_keep_their_level() {
    for (ident, msg) in [
        (
            "app_core_ssh",
            "Accepted publickey for root from 192.0.2.10 port 5000 ssh2: ED25519 SHA256:x",
        ),
        (
            "app_core_ssh",
            "Received disconnect from 192.0.2.10 port 5000:11: disconnected by user\r",
        ),
        (
            "addon_a0d7b954_ssh",
            "Disconnected from user root 192.0.2.10 port 5000",
        ),
        (
            "app_core_mosquitto",
            "s6-rc: info: service legacy-services successfully started",
        ),
    ] {
        let e = container(ident, msg);
        assert_eq!(e.severity, Severity::Info, "{msg}");
    }
    // The same without the fields that name the container.
    let e = parse(json!({
        "MESSAGE": "s6-rc: info: service x successfully started", "PRIORITY": "3",
        "SYSLOG_IDENTIFIER": "app_core_ssh", "_SYSTEMD_UNIT": "docker.service",
        "_TRANSPORT": "journal",
    }));
    assert_eq!(e.severity, Severity::Info);
    // Not a clean end, and no level named: the old guess, or the stream's.
    for (ident, msg) in [
        (
            "app_core_ssh",
            "Failed password for root from 192.0.2.10 port 5000 ssh2",
        ),
        ("app_core_ssh", "s6-rc: warning: unable to start service x"),
        (
            "app_core_ssh",
            "Disconnected from user root 192.0.2.10 port 5000 after an error",
        ),
    ] {
        assert!(container(ident, msg).severity >= Severity::Warning, "{msg}");
    }
    // s6-overlay's own path before `info:` (FT-1432), without the fields that
    // name the container: a named one is info by the FT-1361 guess already.
    let s6 = |msg: &str| {
        parse(json!({
            "MESSAGE": msg, "PRIORITY": "3", "SYSLOG_IDENTIFIER": "app_core_ssh",
            "_SYSTEMD_UNIT": "docker.service", "_TRANSPORT": "journal",
        }))
        .severity
    };
    assert_eq!(
        s6("/package/admin/s6-overlay/libexec/preinit: info: container permissions are fine"),
        Severity::Info
    );
    for msg in [
        "/package/admin/s6-overlay/libexec/preinit: fatal: unable to set up /run",
        "/usr/local/bin/example: info: not one of s6's own",
    ] {
        assert_eq!(s6(msg), Severity::Error, "{msg}");
    }
    // The SSH branch of the same: a login with no container name is info,
    // the same text under another app stays at the stream's level.
    let unnamed = |ident: &str| {
        parse(json!({
            "MESSAGE": "Accepted publickey for root from 192.0.2.10 port 5000 ssh2",
            "PRIORITY": "3", "SYSLOG_IDENTIFIER": ident,
            "_SYSTEMD_UNIT": "docker.service", "_TRANSPORT": "journal",
        }))
    };
    assert_eq!(unnamed("app_core_ssh").severity, Severity::Info);
    assert_eq!(unnamed("app_example").severity, Severity::Error);
    // Somebody else's program with the same text, outside Docker.
    let e = parse(json!({
        "MESSAGE": "s6-rc: info: x", "PRIORITY": "3",
        "SYSLOG_IDENTIFIER": "app_core_ssh", "_SYSTEMD_UNIT": "example.service",
        "_TRANSPORT": "syslog",
    }));
    assert_eq!(e.severity, Severity::Error);
}

fn host(ident: &str, priority: &str, msg: &str) -> Event {
    parse(json!({
        "MESSAGE": msg, "PRIORITY": priority, "SYSLOG_IDENTIFIER": ident,
        "_TRANSPORT": "audit",
    }))
}

fn ha_rollup(c: &Config) -> Rollup {
    let j = &c.collectors.journal;
    Rollup::new(
        j.rollup_lines.clone(),
        j.rollup_tracebacks,
        j.rollup_window_s,
    )
}

#[test]
fn ha_container_start_lines_are_counted() {
    let c = ha_config();
    let mut r = ha_rollup(&c);
    for e in [
        host("audit", "5", "BPF prog-id=12 op=LOAD"),
        host("audit", "5", "BPF prog-id=12 op=UNLOAD"),
        host(
            "audit",
            "5",
            "NETFILTER_CFG table=nat family=2 entries=1 op=nft_register_rule pid=9",
        ),
        host(
            "dockerd",
            "6",
            "time=\"2026-01-02T03:04:05Z\" level=info msg=\"loading\"",
        ),
        host(
            "containerd",
            "3",
            "time=\"2026-01-02T03:04:05Z\" level=info msg=\"loading\"",
        ),
    ] {
        assert!(r.add(&e, 1_000), "not counted: {}", e.message);
    }
    for e in [
        host("audit", "5", "AVC apparmor=\"DENIED\" operation=\"open\""),
        host("audit", "5", "BPF prog-id=12 op=OTHER"),
        host(
            "audit",
            "5",
            "NETFILTER_CFG table=nat family=2 entries=1 op=nft_unregister_rule pid=9",
        ),
        host(
            "audit",
            "5",
            "NETFILTER_CFG table=filter family=2 entries=0 op=xt_replace pid=9",
        ),
        host("audit", "5", "PROCTITLE proctitle=69707461626C6573"),
        host("example", "5", "BPF prog-id=12 op=LOAD"),
        host(
            "dockerd",
            "6",
            "time=\"2026-01-02T03:04:05Z\" level=warning msg=\"slow\"",
        ),
        host(
            "dockerd",
            "6",
            "time=\"2026-01-02T03:04:05Z\" level=info msg=\"pull failed\"",
        ),
    ] {
        assert!(!r.add(&e, 1_000), "swallowed: {}", e.message);
    }
}

/// What a mixed sample leaves behind.
fn left(q: &Quiet, r: &mut Rollup, sample: Vec<Event>) -> Vec<String> {
    sample
        .into_iter()
        .filter(|e| !q.drops(e) && !r.add(e, 1_000))
        .map(|e| e.message)
        .collect()
}

#[test]
fn a_mixed_linux_sample_keeps_only_what_matters() {
    let command = "someone : PWD=/tmp ; USER=root ; COMMAND=/usr/bin/true";
    let failed = "example.service: Failed with result 'exit-code'.";
    let cmd = "(root) CMD (/usr/local/bin/example-job)";
    let daemon_end = "example.service: Deactivated successfully.";
    let got = left(
        &linux_quiet_knowing_jobs(),
        &mut Rollup::default(),
        vec![
            line("sudo", command),
            line(
                "sudo",
                "pam_unix(sudo:session): session closed for user root",
            ),
            line(
                "CRON",
                "pam_unix(cron:session): session closed for user root",
            ),
            line("CRON", cmd),
            user_manager(None, "Startup finished in 150ms."),
            ended("example-job.service"),
            ended("example.service"),
            pid1("example.service", failed),
        ],
    );
    assert_eq!(got, [command, cmd, daemon_end, failed]);
}

#[test]
fn a_mixed_mac_sample_keeps_only_what_matters() {
    let sleep = "Entering Sleep state due to 'Clamshell Sleep'";
    let denial = "Sandbox: example(5) deny(1) forbidden-exec-sugid";
    let got = left(
        &Quiet::default(),
        &mut mac_rollup(),
        vec![
            kernel(SKYWALK),
            kernel(denial),
            power("Process example.1 Summary UserIsActive \"x\""),
            mac_with("powerd", "sleep", "Default", sleep),
        ],
    );
    assert_eq!(got, [denial, sleep]);
}

#[test]
fn a_mixed_home_assistant_sample_keeps_only_what_matters() {
    let c = ha_config();
    let q = Quiet::from_config(&c.collectors.journal, true);
    let login = "Accepted publickey for root from 192.0.2.10 port 5000 ssh2";
    let bad = "Failed password for root from 192.0.2.10 port 5000 ssh2";
    let batmon = "13:16:38 ERROR [sampling] no answer from the pack";
    let push = "tentacle: push to Kora failed: connection refused";
    let got = left(
        &q,
        &mut ha_rollup(&c),
        vec![
            container("app_core_ssh", login),
            container("app_core_ssh", bad),
            container("app_0000_batmon", batmon),
            container("app_0000_flynnos_tentacle", push),
            host("audit", "5", "BPF prog-id=1 op=LOAD"),
        ],
    );
    assert_eq!(got, [login, bad, batmon, push]);
}

#[test]
fn the_installer_fixes_the_smart_drop_ins_mode() {
    let s = std::fs::read_to_string(dist("install.sh")).unwrap();
    assert!(s.contains("smart_dropin=$UNIT_DIR/tentacle.service.d/smart.conf"));
    assert!(s.contains("chmod 0644 \"$smart_dropin\""));
}

/// FT-1870: after a failed run of a short timer's job, its next good end is
/// sent even when the unit is quiet. Nothing else becomes louder.
#[test]
fn only_a_short_timer_job_that_failed_says_its_next_good_run() {
    let inventory = UnitInventory::new(60_000);
    let timer = |starts: &str, every_s| TimerState {
        unit: starts.replace(".service", ".timer"),
        starts: starts.into(),
        last_run_ms: None,
        watched: true,
        running: true,
        every_s,
    };
    inventory.set_timers(
        vec![
            timer("fetch.service", Some(60)),
            timer("nightly.service", None),
        ],
        0,
    );
    let units = ["fetch.service", "nightly.service", "session-1.scope"];
    let q = Quiet::new(units.map(String::from).to_vec(), Vec::new()).with_inventory(inventory);
    for (unit, sent) in units.into_iter().zip([true, false, false]) {
        let at = |t: i64, sev: Severity, msg: String| {
            Event::new("DV-0", Source::Systemd, t, sev, msg).with_unit(unit)
        };
        let done = |t| {
            at(
                t,
                Severity::Info,
                format!("{unit}: Deactivated successfully."),
            )
        };
        assert!(q.drops(&done(0)), "{unit}");
        let failed = format!("{unit}: Failed with result 'exit-code'.");
        assert!(!q.drops(&at(1000, Severity::Warning, failed)), "{unit}");
        assert_eq!(!q.drops(&done(61_000)), sent, "{unit}");
        assert!(q.drops(&done(121_000)), "quiet again: {unit}");
    }
}
