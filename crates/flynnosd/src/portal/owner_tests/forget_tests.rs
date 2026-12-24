//! FT-1554: a stored file is forgotten on one fresh passkey check, and by
//! nothing else. Synthetic files in a temp dir only.

use super::*;
use flynnos_blobs::{BlobId, BlobStore};
use std::path::{Path, PathBuf};

/// The rig with a blob store of its own; the folder to remove afterwards.
fn rig_with_files(name: &str) -> (Rig, PathBuf) {
    let dir = std::env::temp_dir().join(format!("fdforget-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut t = rig();
    let core = Core::new(
        Arc::clone(&t.cmds.core.tron),
        flynnos_mcp::Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_uploads(flynnos_mcp::blobs::Uploads::new(dir.join("blobs"), &[], None, 1 << 30).unwrap());
    t.cmds.core = Arc::new(core);
    (t, dir)
}

/// Upload `text` as an agent; the hash.
fn stored(t: &Rig, text: &str, key: &str) -> String {
    let agent = Principal::mcp("desk-a", "desk-a-s1");
    let (rec, done) = t
        .cmds
        .core
        .upload_bytes(&agent, text.as_bytes().to_vec(), key)
        .unwrap()
        .unwrap();
    assert!(done.is_ok());
    rec.hash
}

fn there(dir: &Path, hash: &str) -> bool {
    let id: BlobId = format!("sha256:{hash}").parse().unwrap();
    BlobStore::path_in(&dir.join("blobs"), &id).exists()
}

fn read(t: &Rig, hash: &str) -> Value {
    let r = t
        .cmds
        .forget_read(&t.stamp(), &format!("blob:sha256:{hash}"));
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body
}

fn forget_of(t: &Rig, hash: &str) -> Value {
    json!([{"op": "forget_file", "blob": format!("blob:sha256:{hash}"),
            "uses": read(t, hash)["uses"]}])
}

/// Plan the forget as the owner: the plan id and the action to approve.
fn planned(t: &Rig, ops: Value) -> (String, String) {
    let p = t
        .cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
        .unwrap_or_else(|r| panic!("{}", r.body));
    let id = p.reply.body["plan_id"].as_str().unwrap().to_owned();
    assert_eq!(
        t.cmds.owner_action(&t.stamp(), &t.cred(), &id),
        Some(p.action.clone())
    );
    (id, p.action)
}

fn refused(t: &Rig, ops: Value) -> CommandReply {
    t.cmds
        .owner_plan(&t.stamp(), &t.cred(), t.env(ops))
        .err()
        .expect("refused")
}

#[test]
fn a_fresh_passkey_forgets_one_file_once_and_leaves_the_others() {
    let (mut t, dir) = rig_with_files("once");
    let gone = stored(&t, "synthetic file to forget", "k-forget-up-1");
    let kept = stored(&t, "synthetic file to keep", "k-forget-up-2");
    let shown = read(&t, &gone);
    assert_eq!(shown["uses"], json!([]), "{shown}");
    assert_eq!(shown["size"], 24, "{shown}");

    let (id, action) = planned(&t, forget_of(&t, &gone));
    assert!(there(&dir, &gone), "a plan deletes nothing");
    let proof = t.step_up(&action);
    let r = t.apply(&proof, &id, "k-own-forget-1");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["purge_incomplete"], false, "{}", r.body);
    assert!(!there(&dir, &gone));
    assert!(there(&dir, &kept));
    assert!(read(&t, &gone).get("forgotten").is_some());

    // the same passkey answer again, and a second plan of the same file
    let again = t.apply(&proof, &id, "k-own-forget-2");
    assert_eq!(again.status, StatusCode::FORBIDDEN, "{}", again.body);
    let r = refused(&t, forget_of(&t, &gone));
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stale_or_borrowed_passkey_answer_forgets_nothing() {
    let (mut t, dir) = rig_with_files("stale");
    let a = stored(&t, "synthetic first", "k-forget-up-1");
    let b = stored(&t, "synthetic second", "k-forget-up-2");
    let (id_a, action_a) = planned(&t, forget_of(&t, &a));
    let (id_b, _) = planned(&t, forget_of(&t, &b));
    // an answer for one file cannot forget another
    let proof = t.step_up(&action_a);
    let r = t.apply(&proof, &id_b, "k-own-forget-1");
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    // an old answer
    let old = t.step_up_at(&action_a, NOW - 3_600_000);
    let r = t.apply(&old, &id_a, "k-own-forget-2");
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert!(there(&dir, &a) && there(&dir, &b));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_use_added_after_the_plan_voids_the_approval() {
    let (mut t, dir) = rig_with_files("changed");
    let hash = stored(&t, "synthetic shared later", "k-forget-up-1");
    let (id, action) = planned(&t, forget_of(&t, &hash));
    let proof = t.step_up(&action);
    let item = written(&t, "note", "k-forget-art");
    as_agent(
        &t,
        json!([{"op": "attach", "id": item, "filename": "late.txt",
                "blob": format!("blob:sha256:{hash}")}]),
        "k-forget-att",
    );
    let r = t.apply(&proof, &id, "k-own-forget-1");
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(there(&dir, &hash));
    assert!(read(&t, &hash).get("forgotten").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nothing_but_the_stepped_up_owner_forgets() {
    let (t, dir) = rig_with_files("who");
    let hash = stored(&t, "synthetic guarded", "k-forget-up-1");
    let ops = forget_of(&t, &hash);
    let tron = &t.cmds.core.tron;
    for who in [
        Principal::mcp("desk-a", "desk-a-s1"),
        Principal::mcp_accept("desk-a", "desk-a-s1"),
        Principal::cli("owner", "cli:local-root:01"),
        Principal::web_human("flynn", "portal:s1"),
    ] {
        assert!(tron.plan(&who, &ops, None).is_err(), "{who:?}");
        assert!(tron.forget_plan(&who, &ops).is_err(), "{who:?}");
    }
    let plain = t.cmds.run_as(
        "flynn",
        &format!("portal:{}", t.me.session_id()),
        t.env(ops.clone()),
    );
    assert_eq!(
        plain.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        plain.body
    );

    // a wrong hash, a list that is not the file's, two files at once
    let mut wrong = ops.clone();
    wrong[0]["blob"] = json!(format!("blob:sha256:{}", "a".repeat(64)));
    assert_eq!(refused(&t, wrong).status, StatusCode::UNPROCESSABLE_ENTITY);
    let mut wrong = ops.clone();
    wrong[0]["uses"] = json!(["FT-1 attachment LK-1"]);
    assert_eq!(refused(&t, wrong).status, StatusCode::CONFLICT);
    let two = json!([ops[0], ops[0]]);
    assert_eq!(refused(&t, two).status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(there(&dir, &hash));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_hidden_kinds_are_the_item_pages_own() {
    assert_eq!(
        flynnos_tron::interim::forget::HIDDEN_KINDS,
        crate::portal_find::HIDDEN_KINDS
    );
}
