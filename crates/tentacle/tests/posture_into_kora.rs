//! Mac security settings through the agent's real pipeline into Kora. The
//! pipeline folds the "is off" lines of one minute into one, so Kora goes by
//! the daily sample (FT-1437).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use kora::batch::{self, Batch};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use ring::signature::{Ed25519KeyPair, KeyPair};
use tentacle::collectors::mac_system::{MacSystem, Posture};
use tentacle::pipeline::{Out, Pipeline, Settings};

const T0: i64 = 1_800_000_000_000;

struct Dir;

impl DeviceDirectory for Dir {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        (id == "DV-4").then(|| DeviceInfo {
            id: id.into(),
            name: "test mac".into(),
            ready: true,
        })
    }
}

/// What the agent sends for one posture reading, the summaries included.
fn agent(p: &Posture) -> Vec<Event> {
    let mut s = Settings::new("DV-4");
    s.os = Some("macos".into());
    let mut pipeline = Pipeline::new(s, T0).expect("pipeline");
    let mac = MacSystem::new(
        Duration::from_secs(60),
        Vec::new(),
        3,
        Duration::from_secs(600),
    );
    let mut raw = Vec::new();
    mac.posture_events("DV-4", T0, p, &mut raw);
    let mut outs = Vec::new();
    for e in raw {
        outs.extend(pipeline.process(e, T0));
    }
    outs.extend(pipeline.flush(T0 + 60_000));
    outs.into_iter()
        .filter_map(|o| match o {
            Out::Event(e) => Some(e),
            Out::WouldHave(_) => None,
        })
        .collect()
}

/// The settings Kora holds open incidents for after taking `events`.
fn raised(tag: &str, accepted: &[&str], events: Vec<Event>) -> BTreeSet<String> {
    let dir = std::env::temp_dir().join(format!("posture-kora-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = KoraConfig {
        enabled: true,
        ..KoraConfig::default()
    };
    cfg.accepted_settings.insert(
        "DV-4".into(),
        accepted.iter().map(|s| s.to_string()).collect(),
    );
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    let kora = Kora::open(
        cfg,
        &dir,
        Arc::new(Dir),
        Arc::new(kora::store::utc_day),
        log,
        T0,
    )
    .expect("kora");
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).expect("key");
    let key = Ed25519KeyPair::from_pkcs8(doc.as_ref()).expect("key");
    let public: [u8; 32] = key.public_key().as_ref().try_into().expect("32 bytes");
    let post = |id: &str, events: Vec<Event>| {
        let b = Batch {
            v: batch::BATCH_V,
            device: "DV-4".into(),
            batch_id: id.into(),
            sent_ms: T0 + 60_000,
            events,
            heartbeats: Vec::new(),
            would_haves: Vec::new(),
        };
        let body = serde_json::to_vec(&b).expect("json");
        kora.ingest(
            &batch::hex(&public),
            &batch::sign(&key, &body),
            &body,
            T0 + 60_000,
        )
    };
    assert_eq!(post("b-hello", Vec::new()).status, 403);
    let print = batch::key_fingerprint(&public);
    kora.accept("DV-4", &print[..8], T0).expect("accept");
    let r = post("b-posture", events);
    assert_eq!(r.status, 200, "{r:?}");
    let open = kora.with_real(|e| {
        e.incidents()
            .filter(|r| r.is_open())
            .filter_map(|r| {
                r.fingerprint
                    .strip_prefix("cond:DV-4:mac_posture_off:")
                    .map(str::to_string)
            })
            .collect()
    });
    let _ = std::fs::remove_dir_all(&dir);
    open
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn an_accepted_setting_hides_no_other_one() {
    let all_off = Posture {
        sip: Some(false),
        filevault: Some(false),
        firewall: Some(false),
        gatekeeper: Some(false),
    };
    let sent = agent(&all_off);
    assert_eq!(
        sent.iter()
            .filter(|e| e.field("state") == Some("off"))
            .count(),
        2,
        "the first line and one summary with its fields: {sent:?}"
    );
    let open = raised("two", &["firewall", "filevault"], sent);
    assert_eq!(open, names(&["gatekeeper", "sip"]));

    let two_off = Posture {
        sip: Some(true),
        filevault: Some(false),
        firewall: Some(false),
        gatekeeper: Some(true),
    };
    let open = raised("one", &["filevault"], agent(&two_off));
    assert_eq!(open, names(&["firewall"]));
}
