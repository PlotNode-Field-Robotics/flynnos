//! FT-1554 (F-103): a forgotten file. The first tests append the record to
//! the stored history themselves and leave the bytes in place: no read may
//! hand them out even then. The later ones forget a file as the owner does.

use disc::{Ctx as AppendCtx, Draft, append};
use disc_sha256::Sha256Digest;
use disc_store_file::{FileStore, Recovery, SyncPolicy};
use flynnos_items::TestSchema;
use flynnos_items::model::{Actor, BLOB_BASE, kinds};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::blobs::{ReadErr, Uploads, blob_uri};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::interim::forget::report;
use flynnos_tron::{
    Done, OwnerProof, OwnerVerifier, Plugin, Plugins, Principal, RulePack, Tron, TronConfig,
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

// Step 2 (F-103, F-104): the owner forgets a file and its bytes go.

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fmforget-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The step-up owner. TRON takes the passkey as checked: the Portal does that.
fn stepped_up() -> Principal {
    Principal::web_owner("flynn", "portal:s1", "pk1")
}

fn stored(core: &Core<FileStore>, text: &str, key: &str) -> String {
    let (sc, err) = upload(core, text, key);
    assert!(!err, "{sc}");
    sc["data"]["blobs"][0]["blob"].as_str().unwrap().to_owned()
}

fn bytes_at(dir: &Path, blob: &str) -> std::path::PathBuf {
    let id = blob.strip_prefix("blob:").unwrap().parse().unwrap();
    flynnos_blobs::BlobStore::path_in(&dir.join("blobs"), &id)
}

fn forget_ops(core: &Core<FileStore>, blob: &str) -> Value {
    let hash = blob.strip_prefix("blob:sha256:").unwrap();
    let report = core.tron.reader().read(|v, _| report(v, hash)).unwrap();
    json!([{"op": "forget_file", "blob": blob, "uses": report.uses()}])
}

/// The ledger half of a forget, without the purge: where a crash leaves it.
fn commit_forget(core: &Core<FileStore>, blob: &str, key: &str) {
    let ops = forget_ops(core, blob);
    let out = core
        .tron
        .forget_plan(&stepped_up(), &ops)
        .unwrap_or_else(|r| panic!("{:?}", r.problems));
    assert!(core.tron.forget_apply(&stepped_up(), out.n, key).is_ok());
}

fn run_op(core: &Core<FileStore>, op: Value, key: &str) -> Value {
    let plan = ok(core, "plan", json!({"ops": [op]}));
    ok(
        core,
        "apply",
        json!({"plan_id": plan["plan_id"], "idempotency_key": key}),
    )
}

/// A file attached to two items (once removed) and named by an article field:
/// every place is listed, its pulled-out text leaves every read, and the file
/// beside it is untouched.
#[test]
fn a_forget_lists_every_use_and_its_pulled_out_text_is_shown_no_more() {
    let dir = scratch("uses");
    let core = procedures(&dir);
    let gone = stored(&core, "synthetic scan", "k-fg-up-1");
    let kept = stored(&core, "synthetic other scan", "k-fg-up-2");
    let made = run_op(
        &core,
        json!({"op": "create", "kind": "article", "fields": {"title": "Synthetic manual",
            "type": "note", "extracted": [
                {"blob": gone, "text": "zebraquill marmalade"},
                {"blob": kept, "text": "heliotrope kept words"}]}}),
        "k-fg-art",
    );
    let id = made["data"]["created_ids"][0].as_str().unwrap().to_owned();
    let note = ok(
        &core,
        "apply",
        json!({"ops": [{"op": "capture", "subject": "a note"}], "idempotency_key": "k-fg-note"}),
    );
    let note = note["data"]["created_ids"][0].as_str().unwrap().to_owned();
    for (i, to) in [&id, &note].into_iter().enumerate() {
        run_op(
            &core,
            json!({"op": "attach", "id": to, "blob": gone, "filename": "scan.txt"}),
            &format!("k-fg-att-{i}"),
        );
    }
    run_op(
        &core,
        json!({"op": "detach", "id": note, "blob": gone}),
        "k-fg-det",
    );
    let uses = forget_ops(&core, &gone)[0]["uses"].to_string();
    assert!(uses.contains(&format!("{id} attachment LK-")), "{uses}");
    assert!(
        uses.contains(&format!("{id} field /extracted/0/blob")),
        "{uses}"
    );
    assert!(
        uses.contains(&format!("{note} attachment LK-")) && uses.contains("(removed)"),
        "{uses}"
    );

    let cached = dir.join("previews/viewer-v1/ab/abcd.json");
    std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
    std::fs::write(&cached, b"synthetic derived text").unwrap();
    commit_forget(&core, &gone, "k-fg-forget");
    assert_eq!(core.purge_forgotten(), Vec::<String>::new());
    assert!(!bytes_at(&dir, &gone).exists());
    assert!(bytes_at(&dir, &kept).is_file());
    assert!(!cached.exists());

    for (tool, args) in [
        ("get", json!({"ids": [id], "view": "full"})),
        ("get", json!({"ids": [id], "view": "history"})),
        ("history", json!({"id": id, "full": true})),
        ("recall", json!({"query": "zebraquill"})),
        ("find", json!({"queries": [{"text": "marmalade"}]})),
    ] {
        let sc = ok(&core, tool, args);
        assert!(
            !sc.to_string().contains("zebraquill marmalade"),
            "{tool}: {sc}"
        );
    }
    let sc = ok(&core, "get", json!({"ids": [id], "view": "full"}));
    assert!(sc.to_string().contains("heliotrope kept words"), "{sc}");
    // a later write of the same words does not bring them back
    let v = sc["items"][0]["v"].clone();
    run_op(
        &core,
        json!({"op": "update", "id": id, "expected_version": v, "set": {"extracted": [
            {"blob": gone, "text": "zebraquill marmalade"},
            {"blob": kept, "text": "heliotrope kept words"}]}}),
        "k-fg-again",
    );
    for view in ["full", "history"] {
        let sc = ok(&core, "get", json!({"ids": [id], "view": view}));
        assert!(!sc.to_string().contains("zebraquill"), "{sc}");
    }
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_live_procedure_blocks_the_forget_and_is_named() {
    let dir = scratch("blocked");
    let core = procedures(&dir);
    let md = "---\nname: work-ticket\ndescription: Work one ticket.\nmetadata:\n  flynnos-catalogue: worker\n---\n# Work a ticket\n";
    let main = stored(&core, md, "k-fg-skill-1");
    let notes = stored(&core, "synthetic notes a procedure needs", "k-fg-skill-2");
    let done = run_op(
        &core,
        json!({"op":"propose","name":"work-ticket","files":[
            {"path":"SKILL.md","sha256":main},{"path":"references/notes.md","sha256":notes}]}),
        "k-fg-skill-prop",
    );
    let id = done["data"]["created_ids"][0].as_str().unwrap().to_owned();
    // only proposed: nothing needs it yet
    let ops = forget_ops(&core, &notes);
    assert!(
        ops.to_string().contains(&format!("{id} field /files/")),
        "{ops}"
    );
    assert!(core.tron.forget_plan(&stepped_up(), &ops).is_ok());

    let session = "cli:local-root:01";
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: session.as_bytes().to_vec(),
        signature: b"ok".to_vec(),
    };
    let owner = core
        .tron
        .owner(&Principal::cli("owner", session), &proof)
        .unwrap();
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
    core.tron.apply(&owner, p.n, "k-fg-skill-confirm").unwrap();

    let refused = core
        .tron
        .forget_plan(&stepped_up(), &forget_ops(&core, &notes))
        .unwrap_err();
    let why = format!("{:?}", refused.problems);
    assert!(
        why.contains(&id) && why.contains("needs this file"),
        "{why}"
    );
    assert!(bytes_at(&dir, &notes).is_file());
    drop((reader, core));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A crash after the record, after the delete and before the cache wipe, and a
/// delete that fails: a later purge finishes each.
#[test]
fn a_purge_cut_short_anywhere_is_finished_by_the_next_one() {
    let dir = scratch("crash");
    let core = boot(&dir);
    let a = stored(&core, "synthetic a", "k-fg-up-a");
    let b = stored(&core, "synthetic b", "k-fg-up-b");
    let cached = dir.join("previews/deriver-v1/ab/abcd.json");
    let fill = || {
        std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
        std::fs::write(&cached, b"synthetic derived").unwrap();
    };

    // after the record
    fill();
    commit_forget(&core, &a, "k-fg-forget-a");
    drop(core);
    let core = boot(&dir);
    assert!(bytes_at(&dir, &a).is_file());
    assert_eq!(core.purge_forgotten(), Vec::<String>::new());
    assert!(!bytes_at(&dir, &a).exists() && !cached.exists());

    // a finished purge is not run again: the cache made since stays
    fill();
    assert_eq!(core.purge_forgotten(), Vec::<String>::new());
    assert!(cached.exists());

    // after the delete, before the wipe: nothing says the purge finished
    let done = dir
        .join("previews/forgotten")
        .join(a.strip_prefix("blob:sha256:").unwrap())
        .with_extension("done");
    std::fs::remove_file(done).unwrap();
    assert_eq!(core.purge_forgotten(), Vec::<String>::new());
    assert!(!cached.exists());

    // a delete that fails is reported and tried again
    commit_forget(&core, &b, "k-fg-forget-b");
    let path = bytes_at(&dir, &b);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir_all(path.join("in-the-way")).unwrap();
    let failed = core.purge_forgotten();
    assert!(
        failed.iter().any(|f| f.contains("still there")),
        "{failed:?}"
    );
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::write(&path, b"synthetic b").unwrap();
    assert_eq!(core.purge_forgotten(), Vec::<String>::new());
    assert!(!path.exists());
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An upload of the same bytes that passed its first check, then waited for
/// the blob store while the file was forgotten and deleted.
#[test]
fn an_upload_racing_a_forget_leaves_no_bytes() {
    let dir = scratch("race-up");
    let core = boot(&dir);
    let blob = stored(&core, "synthetic raced", "k-fg-race-1");
    let held = flynnos_blobs::BlobStore::open(dir.join("blobs"), 1 << 20, 1 << 30).unwrap();
    std::thread::scope(|s| {
        let again = s.spawn(|| upload(&core, "synthetic raced", "k-fg-race-2"));
        std::thread::sleep(std::time::Duration::from_millis(700));
        commit_forget(&core, &blob, "k-fg-race-forget");
        std::fs::remove_file(bytes_at(&dir, &blob)).unwrap();
        drop(held);
        let (sc, err) = again.join().unwrap();
        assert!(err && sc.to_string().contains("forgotten by Flynn"), "{sc}");
    });
    assert!(!bytes_at(&dir, &blob).exists());
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A preview job that was running when its file was forgotten keeps nothing.
#[test]
fn a_preview_job_finishing_after_a_forget_drops_its_output() {
    let dir = scratch("race-preview");
    let cache = flynnos_preview::Cache::new(dir.join("previews"));
    let id = flynnos_blobs::BlobId::of(b"synthetic picture");
    let done = || flynnos_preview::Outcome::Done {
        result: json!({"kind": "none"}),
        jail: json!({}),
    };
    let out = cache.job_or_with(
        &id,
        "text/plain",
        None,
        &flynnos_preview::Job::Preview,
        || {
            cache.mark_forgotten(&id).unwrap();
            cache.wipe().unwrap();
            done()
        },
    );
    assert!(matches!(out, flynnos_preview::Outcome::Failed { .. }));
    cache.put(&id, "text/plain", None, &done()).unwrap();
    // nothing was even made for it: not a folder of the deriver
    std::fs::remove_dir_all(dir.join("previews")).unwrap();
    cache.mark_forgotten(&id).unwrap();
    cache.put(&id, "text/plain", None, &done()).unwrap();
    assert_eq!(std::fs::read_dir(dir.join("previews")).unwrap().count(), 1);
    // a new mark waits for a write in progress, so the wipe comes after it
    let lock = std::fs::File::open(dir.join("previews/forgotten/LOCK")).unwrap();
    lock.lock_shared().unwrap();
    let writing = std::sync::atomic::AtomicBool::new(true);
    std::thread::scope(|s| {
        let mark = s.spawn(|| {
            cache.mark_forgotten(&id).unwrap();
            assert!(!writing.load(std::sync::atomic::Ordering::SeqCst));
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        writing.store(false, std::sync::atomic::Ordering::SeqCst);
        lock.unlock().unwrap();
        mark.join().unwrap();
    });
    fn files(dir: &Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|e| {
                if e.path().is_dir() {
                    files(&e.path())
                } else {
                    vec![e.path()]
                }
            })
            .collect()
    }
    let mut left = files(&dir.join("previews"));
    left.retain(|p| !p.ends_with("forgotten/LOCK"));
    assert_eq!(left, [dir.join("previews/forgotten").join(id.hex())]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Old versions are rebuilt from a write's `before`: no diff, rollback or
/// undo gives a forgotten file's text back.
#[test]
fn a_diff_rollback_or_undo_never_shows_forgotten_text() {
    let dir = scratch("versions");
    let core = procedures(&dir);
    let gone = stored(&core, "synthetic edited scan", "k-fg-ver-up");
    let made = run_op(
        &core,
        json!({"op": "create", "kind": "article", "fields": {"title": "Synthetic manual",
            "type": "note", "extracted": [{"blob": gone, "text": "zebraquill marmalade"}]}}),
        "k-fg-ver-art",
    );
    let id = made["data"]["created_ids"][0].as_str().unwrap().to_owned();
    let v = ok(&core, "get", json!({"ids": [id]}))["items"][0]["v"].clone();
    let edit = run_op(
        &core,
        json!({"op": "update", "id": id, "expected_version": v, "set": {"title": "Edited",
            "extracted": [{"blob": gone, "text": "quokka lantern"}]}}),
        "k-fg-ver-edit",
    );
    let rc = edit["data"]["ledger"]["receipt"].clone();
    commit_forget(&core, &gone, "k-fg-ver-forget");

    let clean = |what: &str, sc: &Value| {
        let text = sc.to_string();
        assert!(!text.contains("zebraquill"), "{what}: {sc}");
        assert!(!text.contains("quokka"), "{what}: {sc}");
    };
    let diff = format!("@codex/diff/{id}/1/2");
    clean(
        "diff",
        &ok(&core, "get", json!({"ids": [diff], "view": "full"})),
    );
    let v = ok(&core, "get", json!({"ids": [id]}))["items"][0]["v"].clone();
    for op in [
        json!({"op": "rollback_article", "id": id, "to": 1, "expected_version": v}),
        json!({"op": "undo", "receipt": rc}),
    ] {
        let (sc, _) = call(&core, "plan", json!({"ops": [op], "preview": "full"}));
        clean("plan", &sc);
    }
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the confirm names: the upload name of a file never attached, every
/// comment naming it, and no upload name when a hidden item uses it.
#[test]
fn a_report_names_the_file_and_counts_hidden_uses() {
    let dir = scratch("names");
    let core = procedures(&dir);
    let report_of = |blob: &str| {
        let hash = blob.strip_prefix("blob:sha256:").unwrap();
        core.tron.reader().read(|v, _| report(v, hash)).unwrap()
    };
    let blob = stored(&core, "synthetic never attached", "k-fg-name-up");
    let r = report_of(&blob);
    assert_eq!(r.names, ["a.txt"]);
    assert_eq!((r.uploaded_by.as_str(), r.name_note), ("a", None));

    let note = ok(
        &core,
        "apply",
        json!({"ops": [{"op": "capture", "subject": "a note"}], "idempotency_key": "k-fg-name-note"}),
    );
    let note = note["data"]["created_ids"][0].as_str().unwrap().to_owned();
    ok(
        &core,
        "apply",
        json!({"ops": [{"op": "comment", "id": note, "body": format!("see {blob}")}],
            "idempotency_key": "k-fg-name-cm"}),
    );
    let uses = report_of(&blob).uses();
    assert!(
        uses.len() == 1 && uses[0].starts_with(&format!("{note} comment cm-")),
        "{uses:?}"
    );

    // a mark is a hidden kind: a count, and the upload name stays unsaid
    let me = Principal::web_human("flynn", "portal:s-test-1");
    let mark = json!([{"op": "create", "kind": "mark", "fields": {
        "target": "gem:item-kind/bug", "style": "yellow", "quote": blob}}]);
    assert!(matches!(
        core.tron.apply_inline(&me, &mark, "k-fg-name-mark"),
        Ok(Done::Applied(_))
    ));
    let r = report_of(&blob);
    assert_eq!((r.hidden, r.places.len()), (1, 1));
    assert_eq!(r.uses().last().map(String::as_str), Some("hidden 1"));
    assert!(r.names.is_empty(), "{:?}", r.names);
    assert!(
        r.name_note.is_some_and(|n| n.contains("hidden item")),
        "a note"
    );
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An upload holding the blob store past the purge's wait: the retry deletes.
#[test]
fn a_purge_kept_out_of_the_store_is_retried() {
    let dir = scratch("retry");
    let core = boot(&dir);
    let blob = stored(&core, "synthetic held", "k-fg-retry-up");
    commit_forget(&core, &blob, "k-fg-retry-forget");
    let held = flynnos_blobs::BlobStore::open(dir.join("blobs"), 1 << 20, 1 << 30).unwrap();
    assert!(!core.purge_forgotten().is_empty());
    assert!(bytes_at(&dir, &blob).is_file());
    let wait = std::time::Duration::from_millis(100);
    let retry = core.retry_purge(&[wait, wait], |_| {}).unwrap();
    std::thread::sleep(wait * 3);
    drop(held);
    retry.join().unwrap();
    assert!(!bytes_at(&dir, &blob).exists());
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}
