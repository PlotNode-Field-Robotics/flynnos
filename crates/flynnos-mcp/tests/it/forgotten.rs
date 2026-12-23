//! FT-1554 step 1 (F-103): what every read says about a forgotten file.
//! Nothing in the product writes the record yet, so the test appends it to the
//! stored history itself. The bytes are left in place: no read may hand them
//! out even then.

use disc::{Ctx as AppendCtx, Draft, append};
use disc_sha256::Sha256Digest;
use disc_store_file::{FileStore, Recovery, SyncPolicy};
use flynnos_items::TestSchema;
use flynnos_items::model::{Actor, BLOB_BASE, kinds};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::{ReadErr, Uploads, blob_uri};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugin, Plugins, RulePack, Tron, TronConfig};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// 2027-01-15, 08:00 UTC.
const T0: i64 = 1_800_000_000_000;

fn boot(dir: &Path) -> Core<FileStore> {
    let mut b = Plugins::builder();
    b.add(Plugin {
        schema: Arc::new(TestSchema::default().with_capture()),
        ops: vec![],
        rules: RulePack {
            plugin: "test",
            rules: vec![],
        },
    })
    .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    let store =
        FileStore::open(&dir.join("history"), SyncPolicy::Always, Recovery::Refuse).unwrap();
    let tron = Tron::boot(
        store,
        b.build(),
        TronConfig::default(),
        Arc::new(ManualClock::new(T0)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_uploads(Uploads::new(dir.join("blobs"), &[], None, 1 << 30).unwrap())
}

fn forget(dir: &Path, hash: &str, stream: u64) {
    let mut store =
        FileStore::open(&dir.join("history"), SyncPolicy::Always, Recovery::Refuse).unwrap();
    let state = disc::load(&store, &Sha256Digest).unwrap();
    let draft = Draft {
        kind: kinds::BLOB_FORGOTTEN,
        sv: 1,
        stream,
        sver: u32::try_from(state.stream_seqs(stream).len()).unwrap() + 1,
        label: 1,
        credential: false,
        basis: None,
        payload: serde_json::to_vec(&json!({
            "m": {"rc": 1, "t": T0, "agent": "owner", "session": "s"},
            "e": "blob_forgotten", "hash": hash,
        }))
        .unwrap(),
    };
    let ctx = AppendCtx {
        t_src: 5_000,
        tsrc: 1,
        ceiling: 4,
        rules: [0; 32],
        steps: 1,
        signer: 0,
    };
    let next = append(&state, &[draft], &ctx, &Sha256Digest).unwrap();
    disc::persist(&mut store, &state, &next).unwrap();
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "a".into(),
            session: "a-s".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn call(core: &Core<FileStore>, tool: &str, args: Value) -> (Value, rmcp::model::CallToolResult) {
    let r = core.call(tool, args.as_object().cloned(), &who());
    (r.structured_content.clone().unwrap_or(Value::Null), r)
}

fn upload(core: &Core<FileStore>, text: &str, key: &str) -> (Value, bool) {
    let (sc, r) = call(
        core,
        "upload",
        json!({"files": [{"text": text, "filename": "a.txt"}], "idempotency_key": key}),
    );
    (sc, r.is_error.unwrap_or(false))
}

fn used(core: &Core<FileStore>) -> u64 {
    let (sc, _) = call(core, "get", json!({"ids": ["@system"]}));
    sc["items"][0]["fields"]["blobs"]["used_bytes"]
        .as_u64()
        .unwrap_or_else(|| panic!("no blobs figure: {sc}"))
}

#[test]
fn a_forgotten_file_is_named_but_never_read_attached_or_uploaded_again() {
    let dir = std::env::temp_dir().join(format!("fmforgot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = boot(&dir);
    let (sc, err) = upload(&core, "secret words", "k-forgot-up-1");
    assert!(!err, "{sc}");
    let blob = sc["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    let hash = blob.strip_prefix("blob:sha256:").unwrap().to_owned();
    let (sc, _) = call(
        &core,
        "apply",
        json!({"ops": [{"op": "capture", "title": "a note"}], "idempotency_key": "k-forgot-item"}),
    );
    let id = sc["data"]["created_ids"][0].as_str().unwrap().to_owned();
    let (plan, _) = call(
        &core,
        "plan",
        json!({"ops": [{"op": "attach", "id": id, "blob": blob, "filename": "a.txt"}]}),
    );
    let (sc, r) = call(
        &core,
        "apply",
        json!({"plan_id": plan["plan_id"], "idempotency_key": "k-forgot-att"}),
    );
    assert_ne!(r.is_error, Some(true), "{sc}");
    assert_eq!(used(&core), 12);
    drop(core);

    forget(&dir, &hash, BLOB_BASE + 1);
    // a hash nothing ever stored: the ledger still opens
    forget(&dir, &"0".repeat(64), BLOB_BASE + 900_000);
    let core = boot(&dir);

    let (sc, r) = call(&core, "get", json!({"ids": [id], "view": "work"}));
    let row = &sc["items"][0]["attachments"][0];
    assert_eq!(row["forgotten"]["at"], T0, "{sc}");
    assert_eq!(row["filename"], "a.txt");
    assert!(row.get("preview").is_none(), "{sc}");
    let content = serde_json::to_string(&r.content).unwrap();
    assert!(!content.contains("resource_link"), "{content}");

    let note = "forgotten by Flynn on 2027-01-15";
    assert_eq!(
        core.read_blob(&blob_uri(&hash), &who()),
        Err(ReadErr::Unavailable(note.into()))
    );
    let (sc, _) = call(
        &core,
        "get",
        json!({"ids": [format!("@view/sha256:{hash}")]}),
    );
    assert_eq!(sc["items"][0]["fields"]["view"]["reason"], note, "{sc}");
    assert!(!sc.to_string().contains("secret words"), "{sc}");
    assert_eq!(used(&core), 0);

    let (sc, err) = upload(&core, "secret words", "k-forgot-up-2");
    assert!(err && sc.to_string().contains(note), "{sc}");
    // the same key again is refused too, not answered from the first time
    let (sc, err) = upload(&core, "secret words", "k-forgot-up-1");
    assert!(err && sc.to_string().contains(note), "{sc}");
    let (sc, _) = call(
        &core,
        "plan",
        json!({"ops": [{"op": "attach", "id": id, "blob": blob, "filename": "b.txt"}]}),
    );
    assert!(
        sc.to_string().contains("was forgotten on 2027-01-15"),
        "{sc}"
    );

    // this step deletes nothing
    let kept = flynnos_blobs::BlobStore::path_in(
        &dir.join("blobs"),
        &format!("sha256:{hash}").parse().unwrap(),
    );
    assert!(kept.is_file());
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}
