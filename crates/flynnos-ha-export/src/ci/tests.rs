//! Tests for the CI publisher: config, the snapshot read from a synthetic
//! PERISCOPE state, the discovery and state payloads, what goes out and
//! when, secrets, and the MQTT wire against an in-process fake broker.

use super::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;

/// Seconds, just after the synthetic poll.
const NOW: i64 = 1_700_000_160;

fn table(s: &str) -> toml::Table {
    s.parse().unwrap()
}

fn cfg() -> CiMqtt {
    CiMqtt {
        enabled: true,
        host: "mqtt.example".into(),
        ..CiMqtt::default()
    }
}

/// A synthetic PERISCOPE state: `example-org/alpha` is measured (two runs
/// queued or running, one job running, two workflows on main); `beta` was
/// never polled; `bad name` is not a repository name.
fn state() -> Value {
    json!({
        "periscope": 2,
        "state": {
            "example-org/alpha": {
                "polled": 1_700_000_100_000i64,
                "error": null,
                "jobs_read": true,
                "open_prs": [],
                "runs": [
                    {"id": 1, "workflow": "ci", "status": "queued"},
                    {"id": 2, "workflow": "ci", "status": "in_progress"},
                    {"id": 3, "workflow": "nightly", "status": "waiting"},
                ],
                "jobs": [
                    {"run": 2, "workflow": "ci", "branch": "main", "job": "test (linux)",
                     "status": "in_progress", "runner": "Runner-Name-7",
                     "labels": ["ubuntu-latest"], "started": 1_700_000_050_000i64},
                    {"run": 2, "workflow": "ci", "branch": "main", "job": "lint",
                     "status": "queued", "runner": "", "labels": ["ubuntu-latest"], "started": null},
                ],
            },
            "example-org/beta": {"polled": null, "error": null, "runs": [], "jobs": []},
            "bad name": {"polled": 1, "runs": [], "jobs": []},
        },
        "main": {
            "example-org/alpha\u{1f}ci": {"red": false, "at": 1_700_000_090_000i64},
            "example-org/alpha\u{1f}Nightly Build": {"red": true, "at": 1_700_000_091_000i64},
            "example-org/beta\u{1f}ci": {"red": false, "at": 1_700_000_090_000i64},
        },
    })
}

fn snap() -> CiSnapshot {
    CiSnapshot::from_state(&state()).unwrap()
}

#[derive(Default, Clone)]
struct Rec(Arc<Mutex<Vec<(String, String, bool)>>>);
impl Sink for Rec {
    fn publish(&mut self, t: &str, p: &str, r: bool) -> bool {
        self.0.lock().unwrap().push((t.into(), p.into(), r));
        true
    }
}
impl Rec {
    fn take(&self) -> Vec<(String, String, bool)> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[derive(Default)]
struct TestHost {
    stop: AtomicBool,
    logs: Mutex<Vec<String>>,
}
impl Host for TestHost {
    fn sleep(&self, d: Duration) -> bool {
        std::thread::sleep(d.min(Duration::from_millis(50)));
        self.stop.load(Ordering::SeqCst)
    }
    fn log(&self, _level: Level, msg: &str) {
        self.logs.lock().unwrap().push(msg.into());
    }
}

fn publisher() -> (CiPublisher<Rec>, Rec) {
    let rec = Rec::default();
    (CiPublisher::new(cfg(), rec.clone(), "0.1.0"), rec)
}

// ---- config ----

#[test]
fn empty_section_is_off_with_defaults() {
    let c = parse(table("")).unwrap();
    assert!(!c.enabled);
    assert_eq!(c, CiMqtt::default());
    assert_eq!(c.topic_prefix, "flynnos/ci");
    assert_eq!(c.interval_s, 60);
    assert_eq!(c.stale_after_s, 600);
    assert_eq!(c.state_file, None);
}

#[test]
fn full_section() {
    let c = parse(table(
        "enabled = true\nhost = \"mqtt.example\"\nport = 1884\nusername = \"u\"\n\
         password_file = \"/etc/x/pw\"\ntopic_prefix = \"a/b\"\ndiscovery_prefix = \"ha\"\n\
         interval_s = 30\nstale_after_s = 120\nstate_file = \"/var/x/state.json\"",
    ))
    .unwrap();
    assert!(c.enabled);
    assert_eq!((c.host.as_str(), c.port), ("mqtt.example", 1884));
    assert_eq!(c.password_file, Some(PathBuf::from("/etc/x/pw")));
    assert_eq!(
        (c.topic_prefix.as_str(), c.discovery_prefix.as_str()),
        ("a/b", "ha")
    );
    assert_eq!((c.interval_s, c.stale_after_s), (30, 120));
    assert_eq!(c.state_file, Some(PathBuf::from("/var/x/state.json")));
}

#[test]
fn refuses_bad_values_and_literal_secrets() {
    let bad = |s: &str| parse(table(s)).unwrap_err();
    assert_eq!(bad("typo = 1"), ConfigError::Unknown("ci_mqtt.typo".into()));
    // the password has no key: only password_file does (RL-51)
    assert_eq!(
        bad("password = \"x\""),
        ConfigError::Unknown("ci_mqtt.password".into())
    );
    for s in [
        "enabled = \"yes\"",
        "port = 0",
        "host = \"has space\"",
        "username = \"\"",
        "password_file = \"relative/pw\"",
        "topic_prefix = \"a/#\"",
        "topic_prefix = \"$SYS/x\"",
        "discovery_prefix = \"\"",
        "interval_s = 14",
        "interval_s = 3601",
        "interval_s = \"60\"",
        "stale_after_s = 59",
        // default interval is 60 s: 119 is below twice that
        "stale_after_s = 119",
        "interval_s = 400\nstale_after_s = 600",
        "state_file = \"state.json\"",
    ] {
        assert!(
            matches!(bad(s), ConfigError::Invalid { .. }),
            "`{s}` should be refused"
        );
    }
    assert!(matches!(
        bad("enabled = true"),
        ConfigError::Invalid { key, .. } if key == "ci_mqtt.host"
    ));
    assert!(matches!(
        bad("password_file = \"/x\""),
        ConfigError::Invalid { key, .. } if key == "ci_mqtt.password_file"
    ));
}

#[test]
fn keys_list_is_what_the_parser_reads() {
    for (k, _) in KEYS {
        let key = k.strip_prefix("ci_mqtt.").unwrap();
        let err = parse(table(&format!("{key} = 0.5"))).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid { .. }), "{k}: {err:?}");
    }
    assert_eq!(KEYS.len(), 10);
}

// ---- the snapshot ----

#[test]
fn snapshot_has_only_measured_repositories() {
    let s = snap();
    assert_eq!(
        s.repos.len(),
        1,
        "beta was never polled, `bad name` is not a repository"
    );
    let r = &s.repos[0];
    assert_eq!(r.repo, "example-org/alpha");
    assert_eq!(r.slug, "example_org_alpha");
    // `waiting` is neither queued nor in progress
    assert_eq!((r.queued, r.in_progress), (1, 1));
    assert!(r.jobs_read && !r.error);
    assert_eq!(r.polled_s, 1_700_000_100);
    assert_eq!(s.newest_poll_s(), Some(1_700_000_100));
    // workflows on main, sorted by name as stored; colours as measured
    let wf: Vec<_> = r
        .workflows
        .iter()
        .map(|w| (w.name.as_str(), w.slug.as_str(), w.passing))
        .collect();
    assert_eq!(
        wf,
        [
            ("Nightly Build", "nightly_build", false),
            ("ci", "ci", true)
        ]
    );
    // only the in-progress job, with its label and never the runner's name
    assert_eq!(
        r.jobs,
        [RunningJob {
            name: "test (linux)".into(),
            workflow: "ci".into(),
            runner_label: "ubuntu-latest".into(),
        }]
    );
}

#[test]
fn a_file_that_is_not_periscope_state_is_refused() {
    assert!(CiSnapshot::from_state(&json!({})).is_err());
    assert!(CiSnapshot::from_state(&json!({"periscope": 1, "state": {}})).is_err());
    assert!(CiSnapshot::from_state(&json!({"periscope": 2})).is_err());
    // nothing polled yet: valid, and empty
    let s = CiSnapshot::from_state(&json!({"periscope": 2, "state": {}})).unwrap();
    assert!(s.repos.is_empty() && s.newest_poll_s().is_none());
}

#[test]
fn outside_text_is_made_safe_and_slugs_are_unique() {
    assert_eq!(text("a\nb\u{202e}c\u{0}d"), "a b c d");
    assert_eq!(text(&"x".repeat(500)).chars().count(), 80);
    assert_eq!(slug("Nightly: Build #2!", 40, "w"), "nightly_build_2");
    assert_eq!(slug("!!!", 40, "workflow"), "workflow");
    assert_eq!(slug("ünï", 40, "w"), "n");
    let mut taken = BTreeSet::new();
    assert_eq!(unique(&mut taken, "ci".into()), "ci");
    assert_eq!(unique(&mut taken, "ci".into()), "ci_2");
    assert_eq!(unique(&mut taken, "ci".into()), "ci_3");
    // two repositories that slug alike stay apart
    let v = json!({"periscope": 2, "state": {
        "o/a.b": {"polled": 5000, "runs": [], "jobs": []},
        "o/a-b": {"polled": 5000, "runs": [], "jobs": []},
    }});
    let s = CiSnapshot::from_state(&v).unwrap();
    let slugs: Vec<_> = s.repos.iter().map(|r| r.slug.as_str()).collect();
    assert_eq!(slugs, ["o_a_b", "o_a_b_2"]);
}

#[test]
fn state_file_is_read_from_disk_and_errors_carry_no_content() {
    let d = scratch("read");
    let f = d.join("state.json");
    std::fs::write(&f, state().to_string()).unwrap();
    assert_eq!(FileSource(f.clone()).read().unwrap().repos.len(), 1);
    std::fs::write(&f, "{\"secret-text\": tru").unwrap();
    let e = FileSource(f.clone()).read().unwrap_err();
    assert!(
        e.contains("not valid JSON") && !e.contains("secret-text"),
        "{e}"
    );
    assert!(
        FileSource(d.join("missing"))
            .read()
            .unwrap_err()
            .contains("cannot read")
    );
    let _ = std::fs::remove_dir_all(&d);
}

// ---- payloads ----

#[test]
fn topics_and_discovery_payload_shape() {
    let s = snap();
    let r = &s.repos[0];
    let c = cfg();
    assert_eq!(state_topic(&c, r), "flynnos/ci/example_org_alpha/state");
    assert_eq!(c.availability_topic(), "flynnos/ci/availability");
    let m = discovery_messages(&c, &s, "0.1.0");
    // queue depth, queued, in progress, running jobs, last observed, two workflows
    assert_eq!(m.len(), 5 + 2);
    let t = "homeassistant/sensor/flynnos_ci_example_org_alpha/queue_depth/config";
    let p: Value = serde_json::from_str(&m[t]).unwrap();
    assert_eq!(p["name"], "Queue depth");
    assert_eq!(p["unique_id"], "flynnos_ci_example_org_alpha_queue_depth");
    assert_eq!(p["has_entity_name"], true);
    assert_eq!(p["state_topic"], "flynnos/ci/example_org_alpha/state");
    assert_eq!(p["value_template"], "{{ value_json.queue_depth }}");
    assert_eq!(
        p["availability"],
        json!([
            {"topic": "flynnos/ci/availability"},
            {"topic": "flynnos/ci/example_org_alpha/availability"},
        ])
    );
    assert_eq!(p["availability_mode"], "all");
    assert_eq!(p["payload_available"], "online");
    assert_eq!(p["payload_not_available"], "offline");
    assert_eq!(p["state_class"], "measurement");
    assert_eq!(p["expire_after"], 600);
    assert_eq!(
        p["device"]["identifiers"],
        json!(["flynnos_ci_example_org_alpha"])
    );
    assert_eq!(p["device"]["name"], "CI example-org/alpha");
    let wf = "homeassistant/sensor/flynnos_ci_example_org_alpha/main_nightly_build/config";
    let w: Value = serde_json::from_str(&m[wf]).unwrap();
    assert_eq!(w["name"], "Nightly Build on main");
    assert_eq!(
        w["value_template"],
        "{{ value_json.workflows['nightly_build'].state }}"
    );
    assert_eq!(
        w["json_attributes_topic"],
        "flynnos/ci/example_org_alpha/state"
    );
    let jobs = "homeassistant/sensor/flynnos_ci_example_org_alpha/running_jobs/config";
    let j: Value = serde_json::from_str(&m[jobs]).unwrap();
    assert!(
        j["json_attributes_template"]
            .as_str()
            .unwrap()
            .contains("value_json.jobs")
    );
    let lp = "homeassistant/sensor/flynnos_ci_example_org_alpha/last_polled/config";
    let l: Value = serde_json::from_str(&m[lp]).unwrap();
    assert_eq!(l["device_class"], "timestamp");
    assert_eq!(l["entity_category"], "diagnostic");
    // read-only: no command or set topic anywhere
    for p in m.values() {
        let v: Value = serde_json::from_str(p).unwrap();
        for k in v.as_object().unwrap().keys() {
            assert!(!k.contains("command") && !k.contains("set_topic"), "{k}");
        }
    }
}

#[test]
fn every_template_reads_a_key_the_state_carries() {
    let s = snap();
    let st = state_json(&s.repos[0]);
    for p in discovery_messages(&cfg(), &s, "0.1.0").values() {
        let v: Value = serde_json::from_str(p).unwrap();
        for key in ["value_template", "json_attributes_template"] {
            let Some(t) = v[key].as_str() else { continue };
            let after = t.split("value_json.").nth(1).expect(t);
            let name: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            assert!(st.get(&name).is_some(), "{t}: state has no `{name}`");
            if name == "workflows" {
                let slug = after.split('\'').nth(1).expect(t);
                assert!(st["workflows"].get(slug).is_some(), "{t}");
            }
        }
    }
}

#[test]
fn state_json_is_measured_values_only() {
    let s = snap();
    let st = state_json(&s.repos[0]);
    assert_eq!(st["queue_depth"], 2);
    assert_eq!(st["queued"], 1);
    assert_eq!(st["in_progress"], 1);
    assert_eq!(st["running_jobs"], 1);
    assert_eq!(st["jobs"][0]["name"], "test (linux)");
    assert_eq!(st["jobs"][0]["runner_label"], "ubuntu-latest");
    assert_eq!(st["last_polled"], "2023-11-14T22:15:00+00:00");
    assert_eq!(st["workflows"]["ci"]["state"], "passing");
    assert_eq!(st["workflows"]["nightly_build"]["state"], "failing");
    // no machine metrics are invented for hosted runners
    let text = st.to_string();
    for word in ["cpu", "memory", "temperature", "disk", "Runner-Name-7"] {
        assert!(!text.contains(word), "{word} in {text}");
    }
}

// ---- what goes out and when ----

#[test]
fn connect_announces_retained_configs_then_states_then_online() {
    let (mut p, rec) = publisher();
    p.on_connect(Ok(snap()), NOW);
    let log = rec.take();
    assert!(
        log.iter().all(|(_, _, retain)| *retain),
        "everything is retained"
    );
    let pos = |t: &str| log.iter().position(|(x, _, _)| x == t).unwrap();
    let last_cfg = log
        .iter()
        .rposition(|(t, _, _)| t.ends_with("/config"))
        .unwrap();
    assert_eq!(
        log.iter()
            .filter(|(t, _, _)| t.ends_with("/config"))
            .count(),
        7
    );
    let state = pos("flynnos/ci/example_org_alpha/state");
    let repo_online = pos(A_AVAIL);
    let online = pos("flynnos/ci/availability");
    assert!(last_cfg < state && state < repo_online && repo_online < online);
    assert_eq!(log[repo_online].1, "online");
    assert_eq!(log[online].1, "online");
    assert_eq!(log.len(), 7 + 1 + 1 + 1);
    serde_json::from_str::<Value>(&log[state].1).unwrap();
}

#[test]
fn a_tick_resends_state_only_and_availability_only_on_change() {
    let (mut p, rec) = publisher();
    p.on_connect(Ok(snap()), NOW);
    rec.take();
    p.tick(Ok(snap()), NOW + 60);
    let log = rec.take();
    assert_eq!(
        log.len(),
        1,
        "one state, no configs, no availability: {log:?}"
    );
    assert!(log[0].0.ends_with("/state"));
}

#[test]
fn stale_or_missing_data_says_offline_and_publishes_no_state() {
    let (mut p, rec) = publisher();
    p.on_connect(Ok(snap()), NOW);
    rec.take();
    // the repository's poll is 601 s old: past the stale limit
    p.tick(Ok(snap()), 1_700_000_100 + 601);
    let log = rec.take();
    assert_eq!(log, [(A_AVAIL.to_string(), "offline".to_string(), true)]);
    // still stale: nothing more is sent
    p.tick(Ok(snap()), 1_700_000_100 + 700);
    assert!(rec.take().is_empty());
    // fresh again: state, then the repository's online
    p.tick(Ok(snap()), NOW);
    let log = rec.take();
    assert_eq!(log.len(), 2);
    assert!(log[0].0.ends_with("/state"));
    assert_eq!((log[1].0.as_str(), log[1].1.as_str()), (A_AVAIL, "online"));
    // an unreadable file takes everything offline through the global topic
    p.tick(Err("cannot read the file".into()), NOW);
    let log = rec.take();
    assert_eq!(
        log,
        [(
            "flynnos/ci/availability".to_string(),
            "offline".to_string(),
            true
        )]
    );
    // and back, once it reads again
    p.tick(Ok(snap()), NOW);
    let log = rec.take();
    assert!(
        log.iter()
            .any(|(t, p, _)| t == "flynnos/ci/availability" && p == "online")
    );
    // nothing polled at all: no entity, no state, only the publisher's own online
    let (mut p, rec) = publisher();
    p.on_connect(Ok(CiSnapshot::default()), NOW);
    assert_eq!(
        rec.take(),
        [(
            "flynnos/ci/availability".to_string(),
            "online".to_string(),
            true
        )]
    );
}

#[test]
fn gone_workflows_and_repositories_are_removed() {
    let (mut p, rec) = publisher();
    p.on_connect(Ok(snap()), NOW);
    rec.take();
    // one workflow leaves main
    let mut s = snap();
    s.repos[0].workflows.retain(|w| w.slug == "ci");
    p.tick(Ok(s), NOW);
    let log = rec.take();
    assert!(
        log.contains(&(
            "homeassistant/sensor/flynnos_ci_example_org_alpha/main_nightly_build/config"
                .to_string(),
            String::new(),
            true
        )),
        "{log:?}"
    );
    // the repository leaves: configs, its state and its availability are cleared
    p.tick(Ok(CiSnapshot::default()), NOW);
    let log = rec.take();
    let cleared: Vec<_> = log.iter().filter(|(_, p, r)| p.is_empty() && *r).collect();
    assert_eq!(
        cleared.len(),
        6 + 1 + 1,
        "six configs, the state and the availability: {log:?}"
    );
    assert!(
        log.iter()
            .any(|(t, _, _)| t == "flynnos/ci/example_org_alpha/state")
    );
    assert!(log.iter().any(|(t, _, _)| t == A_AVAIL));
}

#[test]
fn goodbye_says_offline_retained() {
    let (mut p, rec) = publisher();
    p.goodbye();
    assert_eq!(
        rec.take(),
        [(
            "flynnos/ci/availability".to_string(),
            "offline".to_string(),
            true
        )]
    );
}

#[test]
fn disabled_publishes_and_reads_nothing() {
    struct Panics;
    impl Source for Panics {
        fn read(&mut self) -> Result<CiSnapshot, String> {
            panic!("a disabled publisher must not read");
        }
    }
    let host = Arc::new(TestHost::default());
    let handles = start(CiMqtt::default(), Box::new(Panics), "0.1.0", host.clone()).unwrap();
    assert!(handles.is_empty());
    assert!(host.logs.lock().unwrap().is_empty());
    // and the default config is disabled
    assert!(!CiMqtt::default().enabled);
}

#[test]
fn options_carry_the_last_will_and_no_tls() {
    let c = CiMqtt {
        username: Some("u".into()),
        ..cfg()
    };
    let conn = Connection {
        host: c.host.clone(),
        port: c.port,
        client_id: "flynnosd-ci-mqtt".into(),
        username: Some("u".into()),
        password: Some(Password::new("hunter2-secret")),
    };
    let o = options(&c, &conn);
    let will = o.last_will().unwrap();
    assert_eq!(will.topic, "flynnos/ci/availability");
    assert_eq!(&will.message[..], b"offline");
    assert!(will.retain);
    assert!(matches!(o.transport(), rumqttc::Transport::Tcp));
}

#[cfg(unix)]
#[test]
fn nothing_secret_is_in_any_payload_log_or_debug_text() {
    use std::os::unix::fs::PermissionsExt;
    let secret = "s3cret-Pa55-w0rd";
    let d = scratch("secret");
    let pw = d.join("pw");
    std::fs::write(&pw, format!("{secret}\n")).unwrap();
    std::fs::set_permissions(&pw, std::fs::Permissions::from_mode(0o600)).unwrap();
    let c = CiMqtt {
        username: Some("ci-user".into()),
        password_file: Some(pw.clone()),
        ..cfg()
    };
    // the real password is loaded from the real file ...
    let conn = c.connection().unwrap();
    assert_eq!(conn.password.as_ref().unwrap().expose(), secret);
    // ... and is in no debug text of the config or the connection
    for shown in [format!("{conn:?}"), format!("{conn:#?}"), format!("{c:?}")] {
        assert!(!shown.contains(secret), "{shown}");
    }
    // the publisher runs a whole life against that config: connect, a failed
    // read whose error comes from reading the password file as if it were the
    // state (the worst a bad `state_file` could do), stale data, goodbye
    let host = Arc::new(TestHost::default());
    let rec = Rec::default();
    let mut p = CiPublisher::new(c, rec.clone(), "0.1.0").with_host(host.clone());
    p.on_connect(Ok(snap()), NOW);
    p.tick(FileSource(pw.clone()).read(), NOW);
    p.tick(Ok(snap()), NOW + 100_000);
    p.goodbye();
    let err = FileSource(pw.clone()).read().unwrap_err();
    assert!(!err.contains(secret), "{err}");
    let mut all = String::new();
    for (t, pl, _) in rec.take() {
        all.push_str(&t);
        all.push_str(&pl);
    }
    let logs = host.logs.lock().unwrap().clone();
    assert!(
        !logs.is_empty(),
        "the failed read and the stale data were logged"
    );
    all.push_str(&logs.join("\n"));
    assert!(!all.contains(secret), "{all}");
    assert!(!all.contains("ci-user"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn problems_are_logged_once_each() {
    let host = Arc::new(TestHost::default());
    let (p, _rec) = publisher();
    let mut p = p.with_host(host.clone());
    p.on_connect(Err("no file".into()), NOW);
    p.tick(Err("no file".into()), NOW);
    p.tick(Err("no file".into()), NOW);
    assert_eq!(host.logs.lock().unwrap().len(), 1);
    p.tick(Ok(snap()), NOW);
    assert_eq!(host.logs.lock().unwrap().len(), 2, "and the recovery once");
}

/// A second repository in a snapshot, copied from the first.
fn two_repos(second_polled_s: i64, second_error: bool) -> CiSnapshot {
    let mut s = snap();
    let mut b = s.repos[0].clone();
    b.repo = "example-org/beta".into();
    b.slug = "example_org_beta".into();
    b.polled_s = second_polled_s;
    b.error = second_error;
    s.repos.push(b);
    s
}

const A_AVAIL: &str = "flynnos/ci/example_org_alpha/availability";
const B_AVAIL: &str = "flynnos/ci/example_org_beta/availability";

#[test]
fn freshness_is_decided_per_repository() {
    let (mut p, rec) = publisher();
    // beta's own poll is old; alpha's is fresh
    p.on_connect(Ok(two_repos(1_700_000_100 - 5000, false)), NOW);
    let log = rec.take();
    let find = |t: &str| {
        log.iter()
            .find(|(x, _, _)| x == t)
            .map(|(_, p, _)| p.as_str())
    };
    assert_eq!(find(A_AVAIL), Some("online"));
    assert_eq!(find(B_AVAIL), Some("offline"));
    assert!(find("flynnos/ci/example_org_alpha/state").is_some());
    assert!(
        find("flynnos/ci/example_org_beta/state").is_none(),
        "a stale owner publishes no state"
    );
    // the global topic is about the publisher, and is online
    assert_eq!(find("flynnos/ci/availability"), Some("online"));
    // beta's entities need both topics
    let m = discovery_messages(&cfg(), &two_repos(1, false), "0.1.0");
    let t = "homeassistant/sensor/flynnos_ci_example_org_beta/queue_depth/config";
    let v: Value = serde_json::from_str(&m[t]).unwrap();
    assert_eq!(v["availability_mode"], "all");
    assert_eq!(
        v["availability"],
        json!([{"topic": "flynnos/ci/availability"}, {"topic": B_AVAIL}])
    );
    // a failed poll is stale however recent its numbers are
    let (mut p, rec) = publisher();
    p.on_connect(Ok(two_repos(1_700_000_150, true)), NOW);
    let log = rec.take();
    assert!(log.iter().any(|(t, p, _)| t == B_AVAIL && p == "offline"));
    assert!(
        !log.iter()
            .any(|(t, _, _)| t == "flynnos/ci/example_org_beta/state")
    );
    assert!(log.iter().any(|(t, p, _)| t == A_AVAIL && p == "online"));
    // and it recovers on its own, state first and then online
    p.tick(Ok(two_repos(1_700_000_150, false)), NOW);
    let log = rec.take();
    let st = log
        .iter()
        .position(|(t, _, _)| t == "flynnos/ci/example_org_beta/state")
        .unwrap();
    let on = log
        .iter()
        .position(|(t, p, _)| t == B_AVAIL && p == "online")
        .unwrap();
    assert!(st < on);
}

#[test]
fn running_jobs_are_unknown_not_zero_when_jobs_were_not_read() {
    // an older state file without `jobs_read`, and a repo with no jobs seen
    let mut v = state();
    v["state"]["example-org/alpha"]
        .as_object_mut()
        .unwrap()
        .remove("jobs_read");
    let s = CiSnapshot::from_state(&v).unwrap();
    assert!(!s.repos[0].jobs_read);
    let st = state_json(&s.repos[0]);
    assert!(st["running_jobs"].is_null() && st["jobs"].is_null());
    // the queue counts are unaffected
    assert_eq!(st["queue_depth"], 2);
    // read and genuinely empty is a real zero
    v["state"]["example-org/alpha"]["jobs_read"] = json!(true);
    v["state"]["example-org/alpha"]["jobs"] = json!([]);
    let s = CiSnapshot::from_state(&v).unwrap();
    assert_eq!(state_json(&s.repos[0])["running_jobs"], 0);
    // the sensor turns null into HA's unknown
    let m = discovery_messages(&cfg(), &s, "0.1.0");
    let t = "homeassistant/sensor/flynnos_ci_example_org_alpha/running_jobs/config";
    let p: Value = serde_json::from_str(&m[t]).unwrap();
    // a plain template: Jinja renders null as the text `None`, which HA's MQTT
    // sensor takes as no value (PAYLOAD_NONE clears the state to unknown); an
    // invented word would be an invalid number for a numeric sensor
    assert_eq!(p["value_template"], "{{ value_json.running_jobs }}");
}

/// A sink that refuses while `down` is set.
#[derive(Default, Clone)]
struct Flaky {
    down: Arc<AtomicBool>,
    sent: Rec,
}
impl Sink for Flaky {
    fn publish(&mut self, t: &str, p: &str, r: bool) -> bool {
        !self.down.load(Ordering::SeqCst) && self.sent.publish(t, p, r)
    }
}

#[test]
fn a_config_counts_as_announced_only_once_accepted_and_is_retried() {
    let sink = Flaky::default();
    let mut p = CiPublisher::new(cfg(), sink.clone(), "0.1.0");
    sink.down.store(true, Ordering::SeqCst);
    p.on_connect(Ok(snap()), NOW);
    assert!(sink.sent.take().is_empty(), "nothing was accepted");
    sink.down.store(false, Ordering::SeqCst);
    p.tick(Ok(snap()), NOW);
    let log = sink.sent.take();
    assert_eq!(
        log.iter()
            .filter(|(t, _, _)| t.ends_with("/config"))
            .count(),
        7,
        "every refused config is sent again: {log:?}"
    );
    // state and both availabilities were retried too
    assert!(log.iter().any(|(t, p, _)| t == A_AVAIL && p == "online"));
    assert!(
        log.iter()
            .any(|(t, p, _)| t == "flynnos/ci/availability" && p == "online")
    );
    // once accepted, they are not repeated
    p.tick(Ok(snap()), NOW);
    let log = sink.sent.take();
    assert_eq!(log.len(), 1, "{log:?}");
}

// ---- the wire, against an in-process fake broker ----

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ci-mqtt-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[derive(Default)]
struct Wire {
    connect: Vec<u8>,
    published: Vec<(String, Vec<u8>, bool)>,
    subscribes: u32,
    disconnected: bool,
}

fn read_packet(s: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut first = [0u8; 1];
    s.read_exact(&mut first).ok()?;
    let (mut len, mut mult) = (0usize, 1usize);
    loop {
        let mut d = [0u8; 1];
        s.read_exact(&mut d).ok()?;
        len += (d[0] & 0x7f) as usize * mult;
        if d[0] & 0x80 == 0 {
            break;
        }
        mult *= 128;
        if mult > 128 * 128 * 128 {
            return None;
        }
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    Some((first[0], body))
}

/// A broker that accepts one client, acknowledges what it sends and records it.
fn serve(listener: TcpListener, wire: Arc<Mutex<Wire>>) {
    let Ok((mut s, _)) = listener.accept() else {
        return;
    };
    s.set_read_timeout(Some(Duration::from_secs(30))).ok();
    let Some((h, body)) = read_packet(&mut s) else {
        return;
    };
    assert_eq!(h >> 4, 1, "the first packet is CONNECT");
    wire.lock().unwrap().connect = body;
    s.write_all(&[0x20, 2, 0, 0]).ok(); // CONNACK, accepted
    while let Some((h, body)) = read_packet(&mut s) {
        match h >> 4 {
            3 => {
                let qos = (h >> 1) & 3;
                let retain = h & 1 == 1;
                let tl = u16::from_be_bytes([body[0], body[1]]) as usize;
                let topic = String::from_utf8(body[2..2 + tl].to_vec()).unwrap();
                let mut off = 2 + tl;
                if qos > 0 {
                    s.write_all(&[0x40, 2, body[off], body[off + 1]]).ok(); // PUBACK
                    off += 2;
                }
                wire.lock()
                    .unwrap()
                    .published
                    .push((topic, body[off..].to_vec(), retain));
            }
            12 => {
                s.write_all(&[0xd0, 0]).ok(); // PINGRESP
            }
            8 | 10 => wire.lock().unwrap().subscribes += 1,
            14 => {
                wire.lock().unwrap().disconnected = true;
                break;
            }
            _ => {}
        }
    }
}

struct Connect {
    flags: u8,
    client_id: String,
    will_topic: String,
    will_message: String,
    username: String,
    password: String,
}

fn field(b: &[u8], off: &mut usize) -> String {
    let n = u16::from_be_bytes([b[*off], b[*off + 1]]) as usize;
    *off += 2;
    let v = String::from_utf8(b[*off..*off + n].to_vec()).unwrap();
    *off += n;
    v
}

fn parse_connect(b: &[u8]) -> Connect {
    let mut o = 0;
    assert_eq!(field(b, &mut o), "MQTT");
    assert_eq!(b[o], 4, "MQTT 3.1.1");
    let flags = b[o + 1];
    o += 2 + 2; // flags, keep alive
    let client_id = field(b, &mut o);
    let (mut will_topic, mut will_message) = (String::new(), String::new());
    if flags & 0x04 != 0 {
        will_topic = field(b, &mut o);
        will_message = field(b, &mut o);
    }
    let username = if flags & 0x80 != 0 {
        field(b, &mut o)
    } else {
        String::new()
    };
    let password = if flags & 0x40 != 0 {
        field(b, &mut o)
    } else {
        String::new()
    };
    Connect {
        flags,
        client_id,
        will_topic,
        will_message,
        username,
        password,
    }
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

#[cfg(unix)]
#[test]
fn wire_connect_with_will_retained_publishes_and_clean_goodbye() {
    use std::os::unix::fs::PermissionsExt;
    let secret = "wire-s3cret-pw";
    let d = scratch("wire");
    // a synthetic state, polled just now
    let now = now_epoch();
    let mut v = state();
    v["state"]["example-org/alpha"]["polled"] = json!((now - 10) * 1000);
    let state_path = d.join("state.json");
    std::fs::write(&state_path, v.to_string()).unwrap();
    let pw = d.join("pw");
    std::fs::write(&pw, format!("{secret}\n")).unwrap();
    std::fs::set_permissions(&pw, std::fs::Permissions::from_mode(0o600)).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let wire = Arc::new(Mutex::new(Wire::default()));
    let broker = {
        let w = wire.clone();
        std::thread::spawn(move || serve(listener, w))
    };
    let c = CiMqtt {
        enabled: true,
        host: "127.0.0.1".into(),
        port,
        username: Some("ci-user".into()),
        password_file: Some(pw),
        interval_s: 1,
        state_file: Some(state_path.clone()),
        ..CiMqtt::default()
    };
    let host = Arc::new(TestHost::default());
    let handles = start(c, Box::new(FileSource(state_path)), "0.1.0", host.clone()).unwrap();
    assert_eq!(handles.len(), 2);

    wait_until("online", || {
        wire.lock()
            .unwrap()
            .published
            .iter()
            .any(|(t, p, _)| t == "flynnos/ci/availability" && p == b"online")
    });
    host.stop.store(true, Ordering::SeqCst);
    for h in handles {
        h.join().unwrap();
    }
    broker.join().unwrap();

    let w = wire.lock().unwrap();
    // the CONNECT: login and a retained will on the availability topic
    let c = parse_connect(&w.connect);
    assert_eq!(c.client_id, "flynnosd-ci-mqtt");
    assert_eq!(
        (c.username.as_str(), c.password.as_str()),
        ("ci-user", secret)
    );
    assert_eq!(c.flags & 0x02, 0x02, "clean session");
    assert_eq!(c.flags & 0x20, 0x20, "will retained");
    assert_eq!(c.will_topic, "flynnos/ci/availability");
    assert_eq!(c.will_message, "offline");
    // publish only: no subscribe ever
    assert_eq!(w.subscribes, 0);
    assert!(w.disconnected, "a clean DISCONNECT");
    // every message retained; configs first, then state, then online, then offline last
    assert!(w.published.iter().all(|(_, _, retain)| *retain));
    let topics: Vec<&str> = w.published.iter().map(|(t, _, _)| t.as_str()).collect();
    assert_eq!(topics.iter().filter(|t| t.ends_with("/config")).count(), 7);
    let first_state = topics
        .iter()
        .position(|t| *t == "flynnos/ci/example_org_alpha/state")
        .unwrap();
    let first_online = w
        .published
        .iter()
        .position(|(t, p, _)| t == "flynnos/ci/availability" && p == b"online")
        .unwrap();
    let last_cfg = topics.iter().rposition(|t| t.ends_with("/config")).unwrap();
    assert!(last_cfg < first_state && first_state < first_online);
    let last = w.published.last().unwrap();
    assert_eq!(
        (last.0.as_str(), &last.1[..]),
        ("flynnos/ci/availability", &b"offline"[..])
    );
    // the state on the wire is the measured one
    let st: Value = serde_json::from_slice(&w.published[first_state].1).unwrap();
    assert_eq!(st["queue_depth"], 2);
    assert_eq!(st["workflows"]["ci"]["state"], "passing");
    // the password is only ever in the CONNECT, never in a payload or a log
    for (t, p, _) in &w.published {
        assert!(!String::from_utf8_lossy(p).contains(secret), "{t}");
        assert!(!t.contains(secret));
    }
    for l in host.logs.lock().unwrap().iter() {
        assert!(!l.contains(secret) && !l.contains("ci-user"), "{l}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_repository_dropped_across_a_reconnect_or_a_restart_is_removed() {
    // the topics of the repository itself: configs, state and availability
    let topics = |log: &[(String, String, bool)], empty: bool| {
        log.iter()
            .filter(|(t, p, r)| t.contains("example_org_alpha") && *r && p.is_empty() == empty)
            .map(|(t, _, _)| t.clone())
            .collect::<BTreeSet<_>>()
    };
    let file = std::env::temp_dir().join(format!("ci-announced-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let (p, rec) = publisher();
    let mut p = p.with_state_file(file.clone());
    p.on_connect(Ok(snap()), NOW);
    let (restarted, again) = publisher();
    let mut restarted = restarted.with_state_file(file.clone());
    let announced = topics(&rec.take(), false);
    // five counters and two workflows, the state and the availability
    assert_eq!(announced.len(), 7 + 1 + 1, "{announced:?}");
    p.on_connect(Ok(CiSnapshot::default()), NOW);
    let log = rec.take();
    assert_eq!(topics(&log, true), announced, "{log:?}");
    // the second publisher read the file before the first one emptied it
    restarted.on_connect(Ok(CiSnapshot::default()), NOW);
    let log = again.take();
    assert_eq!(topics(&log, true), announced, "{log:?}");
    let _ = std::fs::remove_file(&file);
}

#[test]
fn a_repository_not_polled_yet_is_not_removed() {
    let (mut p, rec) = publisher();
    p.on_connect(Ok(snap()), NOW);
    rec.take();
    let mut v = state();
    v["state"]["example-org/alpha"]["polled"] = Value::Null;
    p.on_connect(Ok(CiSnapshot::from_state(&v).unwrap()), NOW);
    let log = rec.take();
    assert!(!log.iter().any(|(_, p, _)| p.is_empty()), "{log:?}");
    assert!(log.contains(&(A_AVAIL.to_string(), "offline".to_string(), true)));
}
