//! FT-1913: `Principal::with_server` and `Principal::with_asked`. Their keys
//! go into the journal blob of every write; only the asked ones go into the
//! request hash, and a write without them hashes as it did before. Every id
//! and value is synthetic.

use disc_store_file::MemStore;
use flynnos_devices::fake::FakeDevice;
use flynnos_devices::reach::{Carry, Machine, Raw, Reach};
use flynnos_devices::{
    Ctx, DevicePlugin, Door, DoorSpec, Grant, Hub, NoCredentials, OpSpec, Outcome, Preview,
    Problem, Risk, parse_devices,
};
use flynnos_items::blobs::BlobSchema;
use flynnos_items::store::{BlobIn, CounterRng};
use flynnos_items::{ManualClock, TestSchema};
use flynnos_tron::interim::reach::Command;
use flynnos_tron::{Done, Plugin, Plugins, Principal, RulePack, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

const DEVICES: &str = r#"
[[device]]
id = "lab"
plugin = "fake"
[device.native]

[[device]]
id = "logs"
plugin = "audit"
[device.native]
"#;

/// A device whose one read is audited, so it writes a `read` record.
struct Audited(Vec<OpSpec>);

impl DevicePlugin for Audited {
    fn kind(&self) -> &'static str {
        "audit"
    }
    fn doors(&self) -> &[DoorSpec] {
        &[DoorSpec {
            door: Door::Native,
            via: "http",
        }]
    }
    fn ops(&self) -> &[OpSpec] {
        &self.0
    }
    fn preview(&self, _: &Ctx<'_>, _: &OpSpec, _: &Value) -> Result<Preview, Problem> {
        Ok(Preview {
            summary: "read".into(),
            details: json!({}),
        })
    }
    fn run(&self, _: &Ctx<'_>, _: &OpSpec, _: &Value) -> Result<Outcome, Problem> {
        Ok(Outcome {
            summary: "read".into(),
            data: json!({}),
            snapshot: None,
        })
    }
}

/// A device that is there and says nothing useful.
struct Quiet;

impl Carry for Quiet {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Err("no ssh in this test".into())
    }
}

fn boot() -> Tron<MemStore> {
    let mut b = Plugins::builder();
    for schema in [
        Arc::new(TestSchema::default().with_capture()) as Arc<dyn flynnos_items::schema::Schema>,
        Arc::new(BlobSchema),
    ] {
        b.add(Plugin {
            schema,
            ops: vec![],
            rules: RulePack::default(),
        })
        .unwrap();
    }
    let read = OpSpec::new("audit.log.get", Door::Native, Risk::R0Read, "Read").audited();
    let hub = Hub::new(
        vec![Arc::new(FakeDevice::new()), Arc::new(Audited(vec![read]))],
        parse_devices(DEVICES).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap();
    Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig {
            owner_verifier: None,
            exporter: None,
            devices: Some(Arc::new(hub)),
        },
        Arc::new(ManualClock::new(1_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn plain() -> Principal {
    Principal::mcp("claude", "s1")
}

/// A caller with one extra of each sort.
fn dressed() -> Principal {
    plain()
        .with_server("w", json!("CP-1"))
        .with_asked("paths", json!(["src/**"]))
}

/// The journal blob of the newest receipt.
fn blob(t: &Tron<MemStore>) -> Value {
    t.reader()
        .read(|v, _| v.journal.values().next_back().unwrap().blob.parse())
}

fn has_extras(t: &Tron<MemStore>, what: &str) {
    let b = blob(t);
    assert_eq!(b["w"], json!("CP-1"), "{what}: {b}");
    assert_eq!(b["paths"], json!(["src/**"]), "{what}: {b}");
}

fn applied<T: std::fmt::Debug>(d: Done<T>) -> T {
    match d {
        Done::Applied(t) => t,
        other => panic!("{other:?}"),
    }
}

/// Plan and apply one item; FT-1.
fn seed(t: &Tron<MemStore>, who: &Principal) {
    let p = t
        .plan(
            who,
            &json!([{"op": "create", "kind": "task", "fields": {"title": "One"}}]),
            None,
        )
        .unwrap();
    applied(t.apply(who, p.n, "k-seed").unwrap());
}

fn file() -> BlobIn {
    BlobIn {
        hash: "a".repeat(64),
        size: 3,
        mime: "text/plain".into(),
    }
}

#[test]
fn ft1913_extras_are_not_part_of_who_the_caller_is() {
    assert_eq!(plain(), dressed());
    let hash = |p: &Principal| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        p.hash(&mut h);
        h.finish()
    };
    assert_eq!(hash(&plain()), hash(&dressed()));
    // a plan made before an extra was known is still the caller's to apply
    let t = boot();
    let p = t
        .plan(
            &plain(),
            &json!([{"op": "create", "kind": "task", "fields": {"title": "One"}}]),
            None,
        )
        .unwrap();
    applied(t.apply(&dressed(), p.n, "k1").unwrap());
    has_extras(&t, "apply");
}

#[test]
fn ft1913_extras_reach_the_blob_of_every_ledger_write() {
    let t = boot();
    let who = dressed();
    seed(&t, &who);
    has_extras(&t, "apply");

    applied(t.comment(&who, 1, "a note", "k1").unwrap());
    has_extras(&t, "comment");

    applied(t.comment_many(&who, &[(1, "b".into())], "k2").unwrap());
    has_extras(&t, "comment_many");

    applied(t.record_blobs(&who, &[file()], "k3").unwrap());
    has_extras(&t, "upload");

    let g = applied(t.claim(&who, &[1], 60_000, None, "k4").unwrap());
    has_extras(&t, "claim");

    applied(
        t.renew(&who, g.claim, &g.token, 60_000, None, "k5")
            .unwrap(),
    );
    has_extras(&t, "renew");

    applied(
        t.release(&who, g.claim, Some(&g.token), None, "k6")
            .unwrap(),
    );
    has_extras(&t, "release");

    let g = applied(t.claim(&who, &[1], 60_000, None, "k7").unwrap());
    applied(
        t.release_many(&who, &[(g.claim, Some(g.token))], None, "k8")
            .unwrap(),
    );
    has_extras(&t, "release_many");

    applied(
        t.apply_inline(&who, &json!([{"op": "capture", "title": "two"}]), "k9")
            .unwrap(),
    );
    has_extras(&t, "apply inline");

    applied(
        t.apply_inline(
            &who,
            &json!([{"op": "comment", "id": "FT-1", "body": "c"}]),
            "k10",
        )
        .unwrap(),
    );
    has_extras(&t, "apply inline, comments only");
}

#[test]
fn ft1913_extras_reach_the_blob_of_every_device_record() {
    let t = boot();
    let who = dressed();
    let phases = |t: &Tron<MemStore>| -> Vec<(String, Value, Value)> {
        t.reader().read(|v, _| {
            v.journal
                .values()
                .map(|j| {
                    (
                        j.blob.at("phase").as_str().unwrap_or("").to_owned(),
                        j.blob.at("w").clone(),
                        j.blob.at("paths").clone(),
                    )
                })
                .collect()
        })
    };
    let op = |device: &str, action: &str, args: Value| json!({"op": "device", "device": device, "action": action, "args": args, "why": "test"});
    let p = t
        .plan_devices(
            &who,
            &Grant::all(),
            &json!([
                op("logs", "audit.log.get", json!({})),
                op(
                    "lab",
                    "fake.config.set",
                    json!({"key": "mode", "value": "eco"})
                )
            ]),
        )
        .unwrap();
    applied(t.apply_devices(&who, &Grant::all(), p.n, "k1").unwrap());

    // a command: its records are written by the reach path
    let dir = std::env::temp_dir().join(format!("fos-extras-{}", std::process::id()));
    let reach = Reach::with_carry(&dir, Arc::new(Quiet));
    let machine = Machine {
        id: "DV-1".into(),
        name: "lab".into(),
        addresses: vec!["lab.example".into()],
        port: 22,
        login: "tester".into(),
        host_keys: vec![],
    };
    let command = Command {
        text: "true",
        label: None,
        why: "test",
        wait_s: 1,
        limit_s: 5,
        bytes: 1_000,
    };
    let _ = t.device_run(&who, &reach, &machine, command).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let all = phases(&t);
    let names: Vec<&str> = all.iter().map(|(p, _, _)| p.as_str()).collect();
    assert_eq!(names, ["read", "intent", "outcome", "intent", "outcome"]);
    for (phase, w, paths) in all {
        assert_eq!((w, paths), (json!("CP-1"), json!(["src/**"])), "{phase}");
    }
}

#[test]
fn ft1913_an_extra_never_replaces_the_engines_own_key() {
    let t = boot();
    seed(&t, &plain());
    let who = plain()
        .with_model(Some("test-model".into()))
        .with_server("key", json!("other"))
        .with_server("hash", json!("other"))
        .with_server("model", json!("other"))
        .with_asked("op", json!("other"));
    applied(t.comment(&who, 1, "a note", "k1").unwrap());
    let b = blob(&t);
    assert_eq!(b["key"], json!("k1"));
    assert_eq!(b["op"], json!("comment"));
    assert_eq!(b["model"], json!("test-model"));
    assert_ne!(b["hash"], json!("other"));
}

/// The hashes of requests without extras, as written before there were any
/// (SHA-256 of the canonical request).
#[test]
fn ft1913_a_request_without_asked_extras_hashes_as_before() {
    const COMMENT: &str = "988923d8ce025a8a57ea9995431b250902d3c3d31fe9fa65d10da337518c58d1";
    const MANY: &str = "0f5f89203d67c7678fdb12ddcb8a56e32dc27fdff5e2acd09bff84879fb75fc7";
    const UPLOAD: &str = "b78a7fe9d1ef4c65dab7c427ea9702bfb02c1b03348a216c32ed06fa9485d4fe";
    const CLAIM: &str = "c816a7f39f82fe509100f10493363f8714e63acec2c2acb12c7c0ef619684be1";
    const INLINE: &str = "9517ccb8caed872f8235e9488ad1c0d789487d32feee953fa3e00fedfa20ccab";

    // nothing, and only a server extra: the same hashes
    for who in [plain(), plain().with_server("w", json!("CP-1"))] {
        let t = boot();
        seed(&t, &who);
        let hash = |t: &Tron<MemStore>| blob(t)["hash"].as_str().unwrap().to_owned();
        applied(t.comment(&who, 1, "a note", "k1").unwrap());
        assert_eq!(hash(&t), COMMENT);
        applied(
            t.comment_many(&who, &[(1, "b".into()), (1, "c".into())], "k2")
                .unwrap(),
        );
        assert_eq!(hash(&t), MANY);
        applied(t.record_blobs(&who, &[file()], "k3").unwrap());
        assert_eq!(hash(&t), UPLOAD);
        applied(t.claim(&who, &[1], 60_000, None, "k4").unwrap());
        assert_eq!(hash(&t), CLAIM);
        applied(
            t.apply_inline(
                &who,
                &json!([{"op": "comment", "id": "FT-1", "body": "d"}, {"op": "capture", "title": "two"}]),
                "k5",
            )
            .unwrap(),
        );
        assert_eq!(hash(&t), INLINE);
    }
}

#[test]
fn ft1913_an_asked_extra_is_in_the_hash_and_a_server_extra_is_not() {
    let t = boot();
    seed(&t, &plain());
    let asked = |path: &str| plain().with_asked("paths", json!([path]));

    applied(t.comment(&asked("a/**"), 1, "n", "k1").unwrap());
    let first = blob(&t)["hash"].clone();
    // the same request again replays; another value, or none, is another
    // request under a used key
    assert!(matches!(
        t.comment(&asked("a/**"), 1, "n", "k1").unwrap(),
        Done::Replay { .. }
    ));
    for who in [asked("b/**"), plain()] {
        assert!(matches!(
            t.comment(&who, 1, "n", "k1").unwrap(),
            Done::Reused { .. }
        ));
    }
    applied(t.comment(&plain(), 1, "n", "k2").unwrap());
    assert_ne!(blob(&t)["hash"], first);

    // a server extra may move between the call and its retry
    let at = |m: u64| plain().with_server("rl", json!(m));
    applied(t.comment(&at(1), 1, "n", "k3").unwrap());
    assert!(matches!(
        t.comment(&at(2), 1, "n", "k3").unwrap(),
        Done::Replay { .. }
    ));

    // an upload is asked about before its bytes are stored: the same hash
    applied(t.record_blobs(&asked("a/**"), &[file()], "k4").unwrap());
    assert!(matches!(
        t.upload_seen(&asked("a/**"), &[file()], "k4"),
        Some(Done::Replay { .. })
    ));
    assert!(matches!(
        t.upload_seen(&plain(), &[file()], "k4"),
        Some(Done::Reused { .. })
    ));
}

#[test]
fn ft1913_claim_release_and_apply_hash_asked_extras_too() {
    let t = boot();
    seed(&t, &plain());
    let asked = |v: &str| plain().with_asked("paths", json!([v]));
    let (a, b) = (asked("a/**"), asked("b/**"));
    /// The same call again replays; with another value, or none, the key is
    /// used up.
    macro_rules! only_its_own_replays {
        ($call:ident) => {
            assert!(matches!($call(&a), Done::Replay { .. }));
            assert!(matches!($call(&b), Done::Reused { .. }));
            assert!(matches!($call(&plain()), Done::Reused { .. }));
        };
    }

    let claim = |who: &Principal| t.claim(who, &[1], 60_000, None, "k1").unwrap();
    let g = applied(claim(&a));
    only_its_own_replays!(claim);

    let renew = |who: &Principal| t.renew(who, g.claim, &g.token, 60_000, None, "k2").unwrap();
    applied(renew(&a));
    only_its_own_replays!(renew);

    let release = |who: &Principal| t.release(who, g.claim, Some(&g.token), None, "k3").unwrap();
    applied(release(&a));
    only_its_own_replays!(release);

    let g = applied(t.claim(&plain(), &[1], 60_000, None, "k4").unwrap());
    let release_many = |who: &Principal| {
        t.release_many(who, &[(g.claim, Some(g.token.clone()))], None, "k5")
            .unwrap()
    };
    applied(release_many(&a));
    only_its_own_replays!(release_many);

    let p = t
        .plan(
            &plain(),
            &json!([{"op": "create", "kind": "task", "fields": {"title": "Two"}}]),
            None,
        )
        .unwrap();
    let apply = |who: &Principal| t.apply(who, p.n, "k6").unwrap();
    applied(apply(&a));
    only_its_own_replays!(apply);

    let ops = json!([{"op": "capture", "title": "three"}]);
    let inline = |who: &Principal| t.apply_inline(who, &ops, "k7").unwrap();
    applied(inline(&a));
    only_its_own_replays!(inline);

    let ops = json!([{"op": "mark_seen", "ids": ["FT-1"]}]);
    let seen = |who: &Principal| t.mark_seen_inline(who, &ops, "k8").unwrap();
    applied(seen(&a));
    only_its_own_replays!(seen);
}

#[test]
fn ft1913_a_mark_seen_receipt_carries_the_model_and_the_extras() {
    let t = boot();
    seed(&t, &plain());
    let who = dressed()
        .with_model(Some("test-model".into()))
        .with_server("marks", json!("other"))
        .with_server("user", json!("other"));
    let ops = json!([{"op": "mark_seen", "ids": ["FT-1"]}]);
    applied(t.mark_seen_inline(&who, &ops, "k1").unwrap());
    has_extras(&t, "mark_seen");
    let b = blob(&t);
    assert_eq!(b["model"], json!("test-model"));
    assert_eq!(b["user"], json!("claude"));
    assert_eq!(b["marks"], json!([["FT-1", 1]]));
}

#[test]
fn ft1913_on_one_key_the_servers_value_wins() {
    let t = boot();
    seed(&t, &plain());
    let who = plain()
        .with_asked("w", json!("asked"))
        .with_server("w", json!("server"));
    applied(t.comment(&who, 1, "a note", "k1").unwrap());
    assert_eq!(blob(&t)["w"], json!("server"));
}
