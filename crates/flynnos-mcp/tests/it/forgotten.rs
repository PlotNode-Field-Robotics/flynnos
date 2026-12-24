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
use flynnos_tron::{
    OwnerProof, OwnerVerifier, Plugin, Plugins, Principal, RulePack, Tron, TronConfig,
};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// 2027-01-15, 08:00 UTC.
const T0: i64 = 1_800_000_000_000;

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.signed == session.as_bytes()
    }
}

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
    boot_with(dir, b.build())
}

fn boot_with(dir: &Path, plugins: Plugins) -> Core<FileStore> {
    let store =
        FileStore::open(&dir.join("history"), SyncPolicy::Always, Recovery::Refuse).unwrap();
    let tron = Tron::boot(
        store,
        plugins,
        TronConfig {
            owner_verifier: Some(Arc::new(Verifier)),
            ..Default::default()
        },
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

    let (sc, _) = call(&core, "history", json!({"id": blob}));
    assert_eq!(sc["forgotten"]["at"], T0, "{sc}");
    assert_eq!(sc["entries"][0]["forgotten"]["at"], T0, "{sc}");

    // this step deletes nothing
    let kept = flynnos_blobs::BlobStore::path_in(
        &dir.join("blobs"),
        &format!("sha256:{hash}").parse().unwrap(),
    );
    assert!(kept.is_file());
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

fn procedures(dir: &Path) -> Core<FileStore> {
    boot_with(
        dir,
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
    )
}

fn ok(core: &Core<FileStore>, tool: &str, args: Value) -> Value {
    let (sc, r) = call(core, tool, args);
    assert_ne!(r.is_error, Some(true), "{tool}: {sc}");
    sc
}

fn skill(core: &Core<FileStore>) -> Value {
    let sc = ok(
        core,
        "get",
        json!({"ids": ["@skill/work-ticket"], "max_bytes": 100000}),
    );
    sc["items"][0]["fields"].clone()
}

/// A pass is remembered for the whole process, by digest and by hash. A file
/// forgotten after it passed is refused all the same.
#[test]
fn a_procedure_that_passed_is_refused_once_a_file_of_it_is_forgotten() {
    let dir = std::env::temp_dir().join(format!("fmforgot-skill-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = procedures(&dir);
    let md = "---\nname: work-ticket\ndescription: Work one ticket.\nmetadata:\n  flynnos-catalogue: worker\n---\n# Work a ticket\n";
    let file = |text: &str, key: &str| {
        let (sc, err) = upload(&core, text, key);
        assert!(!err, "{sc}");
        sc["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
    };
    let main = file(md, "k-skill-up-1");
    let notes = file("notes only this test forgets", "k-skill-up-2");
    let ops = json!([{"op":"propose","name":"work-ticket","files":[
        {"path":"SKILL.md","sha256":main},{"path":"references/notes.md","sha256":notes}]}]);
    let plan = ok(&core, "plan", json!({"ops": ops}));
    let done = ok(
        &core,
        "apply",
        json!({"plan_id": plan["plan_id"], "idempotency_key": "k-skill-prop"}),
    );
    let id = done["data"]["created_ids"][0].as_str().unwrap().to_owned();

    let session = "cli:local-root:01";
    let cli = Principal::cli("owner", session);
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: session.as_bytes().to_vec(),
        signature: b"ok".to_vec(),
    };
    let owner = core.tron.owner(&cli, &proof).unwrap();
    let reader = core.tron.reader();
    let schema = reader.schema().clone();
    let shown = reader
        .read(|v, _| {
            flynnos_mcp::skills::show_procedure(v, &*schema, &dir.join("blobs"), &id, None)
        })
        .unwrap();
    let p = core
        .tron
        .plan(
            &owner,
            &json!([{"op":"confirm","id":id,"digest":shown["digest"]}]),
            None,
        )
        .unwrap_or_else(|r| panic!("{:?}", r.problems));
    core.tron.apply(&owner, p.n, "k-skill-confirm").unwrap();
    assert_eq!(skill(&core)["served"], true);
    assert_eq!(core.skills_list(&who()).len(), 1);
    drop((reader, core));

    let hash = notes.strip_prefix("blob:sha256:").unwrap();
    forget(&dir, hash, BLOB_BASE + 2);
    let core = procedures(&dir);
    let f = skill(&core);
    assert_eq!(f["served"], false, "{f}");
    assert!(f.to_string().contains("forgotten by Flynn"), "{f}");
    assert!(core.skills_list(&who()).is_empty());
    let (sc, r) = call(&core, "plan", json!({"ops": ops}));
    assert_eq!(r.is_error, Some(true), "{sc}");
    assert!(sc.to_string().contains("forgotten by Flynn"), "{sc}");
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Undoing a detach would link the file again without any plan op that names
/// it: the store refuses that write itself.
#[test]
fn an_undo_does_not_attach_a_forgotten_file_again() {
    let dir = std::env::temp_dir().join(format!("fmforgot-undo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = boot(&dir);
    let (sc, err) = upload(&core, "words to detach", "k-undo-up");
    assert!(!err, "{sc}");
    let blob = sc["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned();
    let sc = ok(
        &core,
        "apply",
        json!({"ops": [{"op": "capture", "title": "a note"}], "idempotency_key": "k-undo-item"}),
    );
    let id = sc["data"]["created_ids"][0].as_str().unwrap().to_owned();
    let run = |op: Value, key: &str| {
        let plan = ok(&core, "plan", json!({"ops": [op]}));
        ok(
            &core,
            "apply",
            json!({"plan_id": plan["plan_id"], "idempotency_key": key}),
        )
    };
    run(
        json!({"op": "attach", "id": id, "blob": blob, "filename": "a.txt"}),
        "k-undo-attach",
    );
    let detached = run(
        json!({"op": "detach", "id": id, "blob": blob}),
        "k-undo-detach",
    );
    let receipt = detached["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap_or_else(|| panic!("{detached}"))
        .to_owned();
    drop(core);

    forget(
        &dir,
        blob.strip_prefix("blob:sha256:").unwrap(),
        BLOB_BASE + 1,
    );
    let core = boot(&dir);
    let (mut sc, mut r) = call(
        &core,
        "plan",
        json!({"ops": [{"op": "undo", "receipt": receipt}]}),
    );
    if r.is_error != Some(true) {
        (sc, r) = call(
            &core,
            "apply",
            json!({"plan_id": sc["plan_id"], "idempotency_key": "k-undo-undo"}),
        );
    }
    assert_eq!(r.is_error, Some(true), "{sc}");
    assert!(sc.to_string().contains("was forgotten on"), "{sc}");
    let sc = ok(&core, "get", json!({"ids": [id], "view": "work"}));
    assert!(sc["items"][0].get("attachments").is_none(), "{sc}");
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}
