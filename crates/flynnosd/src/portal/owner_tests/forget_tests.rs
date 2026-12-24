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

fn listed(t: &Rig) -> Value {
    let r = t.cmds.unattached_files(&t.stamp());
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body
}

fn blobs_of(list: &Value) -> Vec<String> {
    let rows = list["files"].as_array().unwrap();
    rows.iter()
        .map(|f| f["blob"].as_str().unwrap().replace("blob:sha256:", ""))
        .collect()
}

/// FT-1554: the list holds what no live link, field or comment uses, split
/// into never used and taken off something; the Codex's `waiting` is the
/// first of those.
#[test]
fn the_list_holds_the_files_on_no_item_and_codex_counts_the_same() {
    use flynnos_portal_api::{BlobAnswer, BlobSource};
    let (mut t, dir) = rig_with_files("loose");
    let up = |t: &Rig, n: u32| stored(t, &format!("synthetic {n}"), &format!("k-loose-up-{n}"));
    let [loose, removed, voided, bare, hidden, gone, said, noted] =
        [1, 2, 3, 4, 5, 6, 7, 8].map(|n| up(&t, n));
    let attach = |t: &Rig, id: &str, hash: &str, key: &str| {
        as_agent(
            t,
            json!([{"op": "attach", "id": id, "filename": "synthetic.txt",
                    "blob": format!("blob:sha256:{hash}")}]),
            key,
        );
    };
    let note = written(&t, "note", "k-loose-note");
    attach(&t, &note, &removed, "k-loose-att-1");
    let link = t
        .cmds
        .core
        .tron
        .reader()
        .read(|v, _| v.blob_attachments(&removed)[0].display());
    as_agent(&t, json!([{"op": "detach", "link": link}]), "k-loose-det");
    let dead = written(&t, "note", "k-loose-dead");
    attach(&t, &dead, &voided, "k-loose-att-2");
    as_agent(
        &t,
        json!([{"op": "comment", "id": dead, "body": format!("see blob:sha256:{noted}")}]),
        "k-loose-dead-comment",
    );
    as_agent(
        &t,
        json!([{"op": "void", "id": dead, "expected_version": version(&t, &dead),
                "reason": "synthetic"}]),
        "k-loose-void",
    );
    // bare hex, in capitals, inside a longer text
    let body = format!("manifest: x {}", bare.to_ascii_uppercase());
    as_agent(
        &t,
        json!([{"op": "create", "kind": "article",
                "fields": {"title": "Synthetic manifest", "body": body}}]),
        "k-loose-bare",
    );
    as_agent(
        &t,
        json!([{"op": "create", "kind": "person", "fields": {"full_name": "Synthetic Person"}}]),
        "k-loose-person",
    );
    let who = t.cmds.core.tron.reader().read(|v, _| {
        let it = v.items.values().find(|i| i.kind == "person").unwrap();
        flynnos_items::ids::display(it.id)
    });
    attach(&t, &who, &hidden, "k-loose-att-3");
    as_agent(
        &t,
        json!([{"op": "comment", "id": note, "body": format!("see blob:sha256:{said}")}]),
        "k-loose-comment",
    );
    let (id, action) = planned(&t, forget_of(&t, &gone));
    let proof = t.step_up(&action);
    let r = t.apply(&proof, &id, "k-loose-forget");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    let list = listed(&t);
    let mut got = blobs_of(&list);
    got.sort();
    let mut want = vec![
        loose.clone(),
        removed.clone(),
        voided.clone(),
        noted.clone(),
    ];
    want.sort();
    assert_eq!(got, want, "{list}");
    assert_eq!(list["total"], 4, "{list}");
    assert_eq!(list["never"], 1, "{list}");
    // the never used one is first, and the others say what they were on
    assert_eq!(blobs_of(&list)[0], loose, "{list}");
    let row = |hash: &str| {
        let blob = format!("blob:sha256:{hash}");
        let rows = list["files"].as_array().unwrap();
        rows.iter().find(|f| f["blob"] == blob).unwrap().clone()
    };
    assert_eq!(row(&loose)["never_used"], true, "{list}");
    assert_eq!(row(&loose)["from"], Value::Null, "{list}");
    assert_eq!(row(&removed)["never_used"], false, "{list}");
    assert_eq!(
        row(&removed)["from"],
        json!({"item": note, "removed_at": null}),
        "{list}"
    );
    for hash in [&voided, &noted] {
        let from = row(hash)["from"].clone();
        assert_eq!(from["item"], json!(dead), "{list}");
        assert!(from["removed_at"].is_i64(), "{list}");
    }
    assert_eq!(list["hidden"], 1, "{list}");
    // the one-pass finder and the per-file one agree
    t.cmds.core.tron.reader().read(|v, _| {
        let open: Vec<&str> = v.unused_blobs().iter().map(|(h, _)| *h).collect();
        for hash in v.blobs.keys().filter(|h| v.forgotten_at(h).is_none()) {
            let used = v.blob_uses(hash).iter().any(|u| u.live);
            assert_eq!(!used, open.contains(&hash.as_str()), "{hash}");
        }
        assert_eq!(flynnos_codex::files::waiting(v).len(), 1);
    });

    // a download only, and only for a file in the list
    let src = crate::portal_blob::StoreBlob::new(t.cmds.core.tron.reader(), dir.join("blobs"));
    let BlobAnswer::Found(f) = src.unattached(&loose) else {
        panic!("a file on no item cannot be looked at")
    };
    assert!(!f.show);
    assert!(matches!(src.blob(&loose), BlobAnswer::NotFound));
    for other in [&bare, &hidden, &gone, &said] {
        assert!(
            matches!(src.unattached(other), BlobAnswer::NotFound),
            "{other}"
        );
    }

    // taken off the person: listed, but neither named nor given out
    let link = t
        .cmds
        .core
        .tron
        .reader()
        .read(|v, _| v.blob_attachments(&hidden)[0].display());
    as_agent(&t, json!([{"op": "detach", "link": link}]), "k-loose-det-2");
    let list = listed(&t);
    let row = list["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["blob"] == format!("blob:sha256:{hidden}"))
        .unwrap()
        .clone();
    assert_eq!(row["name_hidden"], true, "{row}");
    assert_eq!(row["names"], json!([]), "{row}");
    assert_eq!(row["never_used"], false, "{row}");
    assert_eq!(row["from"], Value::Null, "{row}");
    assert!(matches!(src.unattached(&hidden), BlobAnswer::NotFound));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_agent_is_not_shown_the_list() {
    let (t, dir) = rig_with_files("list-who");
    let agent = flynnos_auth::portal_session::AgentPrincipal::new("code").unwrap();
    let r = t
        .cmds
        .unattached_files(&Stamp::new(WhoPrincipal::Agent(agent), None));
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    let _ = std::fs::remove_dir_all(&dir);
}

/// FT-1554: a file only an older version of an article names is listed, and
/// the list and the forget sheet say which article.
#[test]
fn a_file_an_older_article_version_names_is_said_to_be_used() {
    let (t, dir) = rig_with_files("older");
    let was = stored(&t, "synthetic old picture", "k-older-up-1");
    let never = stored(&t, "synthetic never named", "k-older-up-2");
    as_agent(
        &t,
        json!([{"op": "create", "kind": "article",
                "fields": {"title": "Synthetic page", "body": format!("see blob:sha256:{was}")}}]),
        "k-older-art",
    );
    let art = t.cmds.core.tron.reader().read(|v, _| {
        let it = v.items.values().find(|i| i.kind == "article").unwrap();
        flynnos_items::ids::display(it.id)
    });
    assert!(read(&t, &was).get("older").is_none());
    as_agent(
        &t,
        json!([{"op": "update", "id": art, "expected_version": version(&t, &art),
                "set": {"body": "no file now"}}]),
        "k-older-upd",
    );
    let list = listed(&t);
    let rows = list["files"].as_array().unwrap();
    let older = |hash: &str| {
        let blob = format!("blob:sha256:{hash}");
        rows.iter().find(|f| f["blob"] == blob).unwrap()["older"].clone()
    };
    assert_eq!(older(&was), json!([art]), "{list}");
    assert_eq!(older(&never), json!([]), "{list}");
    // named only by an older version: waiting, and the row says the article
    assert_eq!(list["never"], 2, "{list}");
    assert!(rows.iter().all(|f| f["from"] == Value::Null), "{list}");
    t.cmds.core.tron.reader().read(|v, _| {
        assert_eq!(flynnos_codex::files::waiting(v).len(), 2);
    });
    assert_eq!(read(&t, &was)["older"], json!([art]));
    let _ = std::fs::remove_dir_all(&dir);
}
