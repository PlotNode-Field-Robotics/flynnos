//! FT-831: a grant write that fails at a key change, then the old key
//! accepted again without a restart. Only reachable from inside the crate:
//! Kora never takes a replaced key back, so the test reloads the enrolment
//! file without it. Device ids are invented.

use std::sync::Arc;

use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

use crate::enrol::Enrolments;
use crate::grants::{self, GrantState};
use crate::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level, batch, lock};

const T0: i64 = 1_800_000_000_000;

struct Dir;

impl DeviceDirectory for Dir {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        Some(DeviceInfo {
            id: id.into(),
            name: "thing".into(),
            ready: true,
        })
    }
}

fn keypair() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap()
}

fn key_bytes(k: &Ed25519KeyPair) -> [u8; 32] {
    k.public_key().as_ref().try_into().unwrap()
}

/// The key knocks and Flynn accepts it.
fn accept(kora: &Kora, k: &Ed25519KeyPair, now: i64) -> Result<String, String> {
    let body = serde_json::to_vec(&json!({
        "v": batch::BATCH_V, "device": "DV-6", "batch_id": "b-hello", "sent_ms": now,
        "events": [], "heartbeats": [], "would_haves": [],
    }))
    .unwrap();
    let r = kora.ingest(
        &batch::hex(&key_bytes(k)),
        &batch::sign(k, &body),
        &body,
        now,
    );
    assert_eq!(r.status, 403, "{r:?}");
    kora.accept("DV-6", &batch::key_fingerprint(&key_bytes(k))[..8], now)
}

#[test]
fn a_failed_write_then_the_old_key_again_gives_no_grant() {
    let dir = std::env::temp_dir().join(format!("kora-revival-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let data = dir.join("kora");
    let log: crate::Log = Arc::new(|_: Level, _: &str| {});
    let kora = Kora::open(
        KoraConfig {
            enabled: true,
            ..KoraConfig::default()
        },
        &data,
        Arc::new(Dir),
        Arc::new(crate::store::utc_day),
        log,
        T0,
    )
    .unwrap();
    let old = keypair();
    accept(&kora, &old, T0).unwrap();
    let body = serde_json::to_vec(&json!({
        "v": kora_core::grant::GRANT_V, "watcher": "DV-6", "subjects": ["DV-10"],
        "scopes": ["probe"], "made_ms": T0,
    }))
    .unwrap();
    let r = kora.grant_request(
        &batch::hex(&key_bytes(&old)),
        &grants::sign(&old, &body),
        &body,
        T0,
    );
    let fp = r.body["fingerprint"].as_str().unwrap().to_string();
    kora.grant_accept("DV-6", &fp, T0).unwrap();
    assert!(
        lock(&kora.inner)
            .effective_grant("DV-6", &key_bytes(&old))
            .is_some()
    );

    // the grant file cannot be written from here on: a folder is in its way
    let file = data.join("grants.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("x")).unwrap();
    assert!(accept(&kora, &keypair(), T0 + 1).is_err());

    // the old key is forgotten, then knocks and is accepted again
    let enrol_file = data.join("enrol.json");
    let mut f: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&enrol_file).unwrap()).unwrap();
    let hex = batch::hex(&key_bytes(&old));
    f["entries"]
        .as_array_mut()
        .unwrap()
        .retain(|e| e["key"] != json!(hex));
    std::fs::write(&enrol_file, serde_json::to_vec(&f).unwrap()).unwrap();
    lock(&kora.inner).enrol = Enrolments::load(&data).unwrap();
    // nothing is left to end, so this accept succeeds
    accept(&kora, &old, T0 + 10).unwrap();

    assert_eq!(kora.grants()[0].state, GrantState::Ended);
    assert!(
        lock(&kora.inner)
            .effective_grant("DV-6", &key_bytes(&old))
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
