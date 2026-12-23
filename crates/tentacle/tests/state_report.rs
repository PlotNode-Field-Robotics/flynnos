//! FT-1374 on the device: what is active, told as read, unknown or absent.
//! Synthetic data only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::expect::{ContainerState, MAX_CONTAINERS, REPORT_EVERY_MS, StateReport};
use tentacle::collectors::Poll;
use tentacle::collectors::docker::parse_containers;
use tentacle::collectors::systemd::{Systemd, parse_active};
use tentacle::state_report::{StateInventory, StateReporter, UnitsSeen, parse_mounts};

const T0: i64 = 1_800_000_000_000;
const MOUNTS: &str = "/dev/sda1 / ext4 rw 0 0\n\
proc /proc proc rw 0 0\n\
/dev/sdb1 /mnt/my\\040data ext4 rw 0 0\n\
systemd-1 /mnt/later autofs rw 0 0\n\
overlay /var/lib/docker/overlay2/abc/merged overlay rw 0 0\n";

fn tmp(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("tentacle-sr-{}-{name}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn reporter(dir: &Path, inv: &StateInventory, systemd: bool, docker: bool) -> StateReporter {
    std::fs::write(dir.join("mounts"), MOUNTS).unwrap();
    StateReporter::new(inv.clone(), systemd, docker, dir.join("mounts"))
}

fn set(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn mounts_are_read_without_the_systems_own() {
    let got = parse_mounts(MOUNTS);
    assert!(got.contains("/mnt/my data"));
    // an automount point that nothing has touched since boot, or that
    // unmounted when idle, is there
    assert!(got.contains("/mnt/later"));
    // its automount unit gone: no line, so it is missing
    assert!(!parse_mounts("/dev/sda1 / ext4 rw 0 0\n").contains("/mnt/later"));
    let d = tmp("mounts");
    let inv = StateInventory::new(300_000);
    let r = reporter(&d, &inv, false, false).report(T0).unwrap();
    assert_eq!(
        r.mounts.unwrap().items.unwrap(),
        ["/", "/mnt/later", "/mnt/my data"].map(String::from)
    );
    // no systemd, no docker: those parts are not there at all
    assert!(r.units.is_none() && r.containers.is_none() && r.installed.is_none());
    // an unreadable table is unknown, not empty
    let mut none = StateReporter::new(inv, false, false, d.join("nope"));
    assert!(none.report(T0).unwrap().mounts.unwrap().items.is_none());
}

#[test]
fn what_was_not_read_is_unknown_never_empty() {
    let d = tmp("unknown");
    let inv = StateInventory::new(300_000);
    let mut r = reporter(&d, &inv, true, true);
    let first = r.report(T0).unwrap();
    assert!(first.units.unwrap().items.is_none());
    assert!(first.containers.unwrap().items.is_none());
    assert!(r.report(T0 + 60_000).is_none(), "every two minutes");
    let at = T0 + REPORT_EVERY_MS;
    inv.set_units(
        Some(UnitsSeen {
            active: set(&["web.service"]),
            oneshot: set(&["once.service"]),
        }),
        at,
    );
    inv.set_containers(Some(Vec::new()), at);
    let second = r.report(at).unwrap();
    assert_eq!(second.units.unwrap().items.unwrap(), ["web.service"]);
    assert_eq!(second.oneshot, ["once.service"]);
    assert_eq!(second.containers.unwrap().items.unwrap(), Vec::new());
    // gone stale, or a failed read: unknown again
    let late = at + 600_000;
    let third = r.report(late).unwrap();
    assert!(third.units.unwrap().items.is_none());
    assert!(third.containers.unwrap().items.is_none());
}

#[test]
fn too_much_is_unknown_and_odd_names_are_left_out() {
    let d = tmp("hostile");
    let inv = StateInventory::new(300_000);
    let mut r = reporter(&d, &inv, true, true);
    inv.set_units(
        Some(UnitsSeen {
            active: (0..5000).map(|i| format!("u{i}.service")).collect(),
            oneshot: BTreeSet::new(),
        }),
        T0,
    );
    let c = |name: &str| ContainerState {
        name: name.into(),
        state: "running".into(),
        health: String::new(),
    };
    inv.set_containers(Some(vec![c("fine"), c("a b\n"), c(&"x".repeat(5000))]), T0);
    let got = r.report(T0).unwrap();
    let units = got.units.unwrap();
    assert!(units.over && units.items.is_none());
    assert_eq!(got.containers.unwrap().items.unwrap(), vec![c("fine")]);
    let at = T0 + REPORT_EVERY_MS;
    inv.set_containers(
        Some((0..=MAX_CONTAINERS).map(|i| c(&format!("c{i}"))).collect()),
        at,
    );
    let containers = r.report(at).unwrap().containers.unwrap();
    assert!(containers.over && containers.items.is_none());
    inv.set_installed_over(true);
    assert!(r.report(at + REPORT_EVERY_MS).unwrap().installed_over);
}

#[test]
fn a_container_list_keeps_name_state_and_health_only() {
    let body = br#"[
      {"Names":["/web","/other/web"],"State":"running","Status":"Up 2 hours (healthy)",
       "Labels":{"secret.label":"s3cr3t"},"Command":"run --token s3cr3t","Image":"private/img"},
      {"Names":["/db"],"State":"exited","Status":"Exited (0) 3 days ago"}
    ]"#;
    let got = parse_containers(body).unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].name, "web");
    assert_eq!(got[0].health, "healthy");
    assert_eq!(got[1].state, "exited");
    let text = serde_json::to_string(&got).unwrap();
    for leak in ["s3cr3t", "secret.label", "private/img"] {
        assert!(!text.contains(leak), "{text}");
    }
    assert!(parse_containers(b"{\"message\":\"forbidden\"}").is_none());
}

#[cfg(unix)]
#[test]
fn the_list_is_asked_of_the_dockers_own_socket() {
    use std::io::{Read, Write};
    use tentacle::collectors::docker::{LIST_REQUEST, list_containers};
    let d = tmp("sock");
    let path = d.join("s");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        for reply in [
            "HTTP/1.0 200 OK\r\n\r\n[{\"Names\":[\"/web\"],\"State\":\"running\"}]",
            "HTTP/1.0 403 Forbidden\r\n\r\n[]",
        ] {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = vec![0; LIST_REQUEST.len()];
            s.read_exact(&mut got).unwrap();
            assert_eq!(got, LIST_REQUEST.as_bytes());
            s.write_all(reply.as_bytes()).unwrap();
        }
    });
    let socket = path.to_str().unwrap();
    assert_eq!(list_containers(socket).unwrap()[0].name, "web");
    // a proxy that does not allow the list: unknown
    assert!(list_containers(socket).is_none());
    server.join().unwrap();
    assert!(list_containers("/nonexistent/socket").is_none());
}

#[test]
fn only_active_services_sockets_and_timers_count() {
    let json = br#"[
      {"unit":"a.service","active":"active"},
      {"unit":"b.service","active":"inactive"},
      {"unit":"c.service","active":"failed"},
      {"unit":"d.service","active":"activating"},
      {"unit":"e.timer","active":"active"},
      {"unit":"f.mount","active":"active"}
    ]"#;
    assert_eq!(parse_active(json), set(&["a.service", "e.timer"]));
}

#[cfg(unix)]
#[test]
fn a_poll_tells_active_one_shot_and_installed_units() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmp("poll");
    let script = d.join("systemctl");
    std::fs::write(
        &script,
        "#!/bin/sh\n\
         case \"$*\" in\n\
           list-unit-files*) printf 'web.service enabled\\nonce.service enabled\\nidle.service disabled\\nkeep.service enabled\\n' ;;\n\
           list-units*) echo '[{\"unit\":\"web.service\",\"active\":\"active\"},{\"unit\":\"once.service\",\"active\":\"inactive\"}]' ;;\n\
           *ActiveState*) printf 'Id=web.service\\nNames=web.service www.service\\nActiveState=active\\nType=simple\\n\\nId=once.service\\nNames=once.service\\nActiveState=inactive\\nType=oneshot\\nRemainAfterExit=no\\n\\nId=wg.service\\nNames=wg.service\\nActiveState=active\\nType=oneshot\\nRemainAfterExit=yes\\n' ;;\n\
           *) printf 'Id=idle.service\\nNames=idle.service\\nType=simple\\n\\nId=keep.service\\nType=oneshot\\nRemainAfterExit=yes\\n' ;;\n\
         esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let inv = StateInventory::new(300_000);
    let mut sd = Systemd::new(
        script.to_string_lossy().into_owned(),
        Duration::from_secs(30),
        3,
        Duration::from_secs(600),
    )
    .with_state(inv.clone());
    sd.poll("DV-1", T0, &mut Vec::new()).unwrap();
    let seen = inv.units(T0).unwrap();
    // a one-shot that remains after exit is judged like any service
    assert_eq!(
        seen.active,
        set(&["web.service", "wg.service", "www.service"])
    );
    assert_eq!(seen.oneshot, set(&["once.service"]));
    let mut r = reporter(&d, &inv, true, false);
    let report: StateReport = r.report(T0).unwrap();
    assert_eq!(
        report.installed.unwrap().names.unwrap(),
        [
            "idle.service",
            "keep.service",
            "once.service",
            "web.service"
        ]
    );
    // systemctl gone: unknown, never "nothing is active"
    std::fs::remove_file(&script).unwrap();
    assert!(sd.poll("DV-1", T0 + 30_000, &mut Vec::new()).is_err());
    assert!(inv.units(T0 + 30_000).is_none());
}
