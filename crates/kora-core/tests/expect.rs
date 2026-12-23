//! FT-1374 in kora-core: the map's list, the names a report carries and the
//! report on the wire. Synthetic data only.

use kora_core::expect::{
    ContainerState, Section, StateReport, container_sent, mount_sent, unit_sent,
};
use kora_core::incident::{Expect, ItemKind};
use kora_core::wire::Heartbeat;
use kora_core::{DependencyMap, Scrubber};
use serde_json::json;

fn node(body: &str) -> String {
    format!("[node.a]\nkind = \"service\"\n{body}\n")
}

#[test]
fn a_map_lists_what_should_run_and_what_is_off() {
    let map = DependencyMap::parse(
        r#"
[node.web]
kind = "service"
match = ["unit=web", "container=proxy"]
expect = "running"
why = "the portal"

[node.data]
kind = "mount"
match = ["mount=/mnt/data/"]
expect = "running"

[node.old]
kind = "service"
match = ["unit=old.timer"]
expect = "off"

[node.plain]
kind = "service"
match = ["unit=plain.service"]
"#,
    )
    .unwrap();
    let got: Vec<(ItemKind, String, Expect)> = map
        .expected()
        .into_iter()
        .map(|x| (x.kind, x.name, x.expect))
        .collect();
    assert_eq!(
        got,
        vec![
            (ItemKind::Unit, "old.timer".into(), Expect::Off),
            (ItemKind::Unit, "web.service".into(), Expect::Running),
            (ItemKind::Container, "proxy".into(), Expect::Running),
            (ItemKind::Mount, "/mnt/data".into(), Expect::Running),
        ]
    );
    assert_eq!(map.expected()[1].why.as_deref(), Some("the portal"));
}

#[test]
fn a_bad_expect_refuses_the_map() {
    let long = format!(
        "match = [\"unit=a\"]\nexpect = \"off\"\nwhy = \"{}\"",
        "x".repeat(201)
    );
    let bad = [
        "match = [\"unit=a\"]\nexpect = \"on\"",
        "match = [\"unit=a\"]\nexpect = \"\"",
        "match = [\"unit=a\"]\nexpect = true",
        "match = [\"unit=a\"]\nwhy = \"no expect\"",
        "match = [\"source=kmsg\"]\nexpect = \"running\"",
        "match = [\"unit=data.mount\"]\nexpect = \"running\"",
        long.as_str(),
    ];
    for body in bad {
        assert!(DependencyMap::parse(&node(body)).is_err(), "{body}");
    }
    let both = "[node.a]\nkind = \"service\"\nmatch = [\"unit=x\"]\nexpect = \"running\"\n\
                [node.b]\nkind = \"service\"\nmatch = [\"unit=x.service\"]\nexpect = \"off\"\n";
    assert!(DependencyMap::parse(both).is_err());
}

#[test]
fn a_name_the_scrubber_would_change_is_not_sent() {
    let mut s = Scrubber::default();
    assert!(unit_sent(&mut s, "web.service"));
    assert!(!unit_sent(&mut s, "a b.service"));
    assert!(container_sent(&mut s, "proxy_1"));
    for bad in ["", "a b", "a\nb", "a/b", &"c".repeat(129)] {
        assert!(!container_sent(&mut s, bad), "{bad:?}");
    }
    assert!(mount_sent(&mut s, "/mnt/my data"));
    assert!(mount_sent(&mut s, "/devices"));
    for bad in [
        "mnt",
        "/proc/fs",
        "/sys",
        "/var/lib/docker/overlay2/abc",
        "/mnt/a\tb",
        &format!("/{}", "m".repeat(256)),
    ] {
        assert!(!mount_sent(&mut s, bad), "{bad:?}");
    }
}

fn old_heartbeat() -> serde_json::Value {
    json!({
        "v": kora_core::wire::HEARTBEAT_V,
        "device": "DV-13",
        "time_ms": 1_800_000_000_000_i64,
        "seq": 1,
        "tentacle_version": "0.3.58",
        "interval_ms": 60_000,
        "uptime_s": 100,
        "spool_depth": 0,
        "spool_dropped": 0,
        "parked": 0,
        "held": 0,
        "collectors": {}
    })
}

#[test]
fn old_and_new_heartbeats_read_both_ways() {
    // an old Tentacle: no report, so no judgement
    let old: Heartbeat = serde_json::from_value(old_heartbeat()).unwrap();
    assert!(old.state.is_none());
    assert!(!serde_json::to_string(&old).unwrap().contains("state"));
    // a field this version does not know is passed over, which is how an old
    // server takes `state`
    let mut newer = old_heartbeat();
    newer["something_newer"] = json!({"a": [1, 2]});
    assert!(serde_json::from_value::<Heartbeat>(newer).is_ok());
}

#[test]
fn unknown_and_empty_and_absent_stay_apart() {
    let report = StateReport {
        units: Some(Section { items: None }),
        mounts: Some(Section {
            items: Some(Vec::new()),
        }),
        containers: None,
        ..StateReport::default()
    };
    let text = serde_json::to_string(&report).unwrap();
    assert_eq!(text, r#"{"units":{},"mounts":{"items":[]}}"#);
    let back: StateReport = serde_json::from_str(&text).unwrap();
    assert_eq!(back, report);
    assert!(back.units.unwrap().read(10).is_none());
    assert_eq!(back.mounts.unwrap().read(10), Some(&[][..]));
    // over the limit is not believed
    let many = Section {
        items: Some(vec![ContainerState::default(); 3]),
    };
    assert!(many.read(2).is_none());
}
