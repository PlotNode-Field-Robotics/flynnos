//! `flynnosd owner …`: owner-only ticket ops from the box itself, until
//! FLYNN KEY (Touch ID, K-6) exists.
//!
//! The owner proof for now is **local root**: whoever is root on this box may
//! act as the owner, on the CLI channel. Nothing else changes: TRON still
//! plans and applies every op, CLU still judges it, and the running service
//! stays the ledger's only writer. This command is a thin client: it sends
//! the ops over a Unix socket to the service, which checks the peer's uid
//! (kernel-reported, `SO_PEERCRED`) and only then asks TRON for an owner
//! principal.
//!
//! ```text
//! <data>/disc.seg.mcp/owner.sock   mode 0600, in the 0700 run directory
//! ```
//!
//! The socket is not on the network and is not the MCP socket: MCP clients
//! are always agents, and no MCP or HTTP request can reach this one.
//!
//! In the ledger the batch is stamped with the principal's session,
//! `cli:local-root:<random>`, and the agent `owner`: the channel and the kind
//! of proof show in every record, apart from a future Touch ID proof (a
//! different `key_id`, a different session prefix).
//!
//! Limit: anyone who is root on the box (including a sudo account used by an
//! agent) can act as the owner. That is the accepted cost of this interim
//! proof (docs/design/owner-local-root.md).

use crate::cli::OwnerCmd;
use crate::commands::Ctx;
use crate::logging;
use crate::store::MCP_RUN_DIR;
use disc_store_file::FileStore;
use flynnos_auth::portal_session::{LinkKind, OwnerPath, PortalError};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::plan::{
    MAX_LINKS, MAX_TEXT_LINKS, TEXT_LINK_KEY, TEXT_LINK_VALUE, capped_text_links,
    missing_text_links, parse_id,
};
use flynnos_items::schema::Schema;
use flynnos_items::store::{OsRng, Rng};
use flynnos_platform::Shutdown;
use flynnos_portal_api::{AuthError, PortalAuth};
use flynnos_records::kinds::{INSTRUCTION, RULE};
use flynnos_tron::interim::{ApplyErr, Done};
use flynnos_tron::{OwnerProof, OwnerVerifier, Principal, Tron};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The proof kind written into the session of every batch made this way.
pub const KEY_ID: &str = "local-root";
/// The agent name of the owner on the CLI channel.
pub const OWNER_AGENT: &str = "owner";
/// The socket's file name inside the run directory.
pub const SOCKET_FILE: &str = "owner.sock";
/// The longest answer the client reads.
/// The largest answer read: `owner show` carries up to
/// `flynnos_mcp::skills::SHOW_BUDGET` of text, JSON-escaped.
const MAX_REPLY: u64 = 8 << 20;
/// The longest request line the service reads.
const MAX_REQUEST: u64 = 1 << 20;
/// How long the service waits for a request and a client for the answer.
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// The socket of the service whose data dir is `data`.
pub fn socket_path(data: &Path) -> PathBuf {
    data.join(MCP_RUN_DIR).join(SOCKET_FILE)
}

/// Whether `uid` may act as the owner: root. The `test-owner-uid` feature
/// (tests only, never in a release build) adds one uid named by
/// `FLYNNOS_TEST_OWNER_UID`, so the real binaries can be tested without root.
fn is_owner_uid(uid: u32) -> bool {
    uid == 0 || test_uid() == Some(uid)
}

#[cfg(feature = "test-owner-uid")]
fn test_uid() -> Option<u32> {
    std::env::var("FLYNNOS_TEST_OWNER_UID").ok()?.parse().ok()
}

#[cfg(not(feature = "test-owner-uid"))]
fn test_uid() -> Option<u32> {
    None
}

/// The service's check of an owner proof. The proof carries a secret that is
/// made at start-up and lives only in the service's memory; the only code
/// that can present it is the socket handler below, after it has seen a
/// root peer. Never configured for MCP or HTTP: [`Tron::owner`] already
/// refuses those channels.
pub struct LocalRoot {
    secret: [u8; 32],
}

impl LocalRoot {
    pub fn new() -> Arc<LocalRoot> {
        let mut secret = [0u8; 32];
        OsRng.fill(&mut secret);
        Arc::new(LocalRoot { secret })
    }

    fn proof(&self, session: &str) -> OwnerProof {
        OwnerProof {
            key_id: KEY_ID.into(),
            signed: session.as_bytes().to_vec(),
            signature: self.secret.to_vec(),
        }
    }
}

impl OwnerVerifier for LocalRoot {
    fn verify(&self, session: &str, proof: &OwnerProof) -> bool {
        // fold every byte, no early exit
        let same = proof.signature.len() == self.secret.len()
            && proof
                .signature
                .iter()
                .zip(self.secret.iter())
                .fold(0u8, |a, (x, y)| a | (x ^ y))
                == 0;
        proof.key_id == KEY_ID && proof.signed == session.as_bytes() && same
    }
}

/// Run the owner socket on its own thread. Returns when `shutdown` is
/// requested and the socket is gone.
pub fn serve(
    tron: Arc<Tron<FileStore>>,
    verifier: Arc<LocalRoot>,
    portal: Option<Arc<PortalAuth>>,
    kora: Option<Arc<kora::Kora>>,
    data: &Path,
    shutdown: Shutdown,
) -> Result<JoinHandle<()>, String> {
    let path = socket_path(data);
    // the blob store beside the ledger, read by `owner show`
    let blobs = data.join("blobs");
    let dir = path.parent().expect("the socket has a directory");
    flynnos_mcp::hub::ensure_run_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // a socket left by a crash; the data lock says nobody else is serving
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path)
        .map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    logging::info(
        "owner socket up",
        &[("socket", &path.display().to_string())],
    );
    std::thread::Builder::new()
        .name("owner-socket".into())
        .spawn(move || {
            while !shutdown.sleep(Duration::from_millis(100)) {
                while let Ok((stream, _)) = listener.accept() {
                    // accepted sockets can inherit O_NONBLOCK (macOS/BSD):
                    // the timeouts below only work on a blocking socket
                    if stream.set_nonblocking(false).is_err() {
                        continue;
                    }
                    // one at a time: a person at a prompt, and a peer that
                    // is not root is turned away before anything is read
                    handle(
                        stream,
                        &tron,
                        &verifier,
                        &blobs,
                        portal.as_deref(),
                        kora.as_deref(),
                    );
                }
            }
            let _ = std::fs::remove_file(&path);
        })
        .map_err(|e| format!("cannot start the owner socket thread: {e}"))
}

fn peer_uid(stream: &UnixStream) -> Option<u32> {
    flynnos_mcp::hub::peer_uid(stream)
}

fn handle(
    stream: UnixStream,
    tron: &Tron<FileStore>,
    verifier: &LocalRoot,
    blobs: &Path,
    portal: Option<&PortalAuth>,
    kora: Option<&kora::Kora>,
) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let reply = match respond(&stream, tron, verifier, blobs, portal, kora) {
        Ok(v) | Err(v) => v,
    };
    let mut s = &stream;
    let _ = writeln!(s, "{reply}");
}

fn refuse(code: &str, message: impl Into<String>) -> Value {
    json!({"ok": false, "code": code, "message": message.into()})
}

fn respond(
    stream: &UnixStream,
    tron: &Tron<FileStore>,
    verifier: &LocalRoot,
    blobs: &Path,
    portal: Option<&PortalAuth>,
    kora: Option<&kora::Kora>,
) -> Result<Value, Value> {
    match peer_uid(stream) {
        Some(uid) if is_owner_uid(uid) => {}
        _ => {
            return Err(refuse(
                "not_permitted",
                "the owner socket takes local root only",
            ));
        }
    }
    let mut line = String::new();
    BufReader::new(stream.take(MAX_REQUEST))
        .read_line(&mut line)
        .map_err(|e| refuse("invalid_argument", format!("cannot read the request: {e}")))?;
    let req: Value = serde_json::from_str(line.trim())
        .map_err(|e| refuse("invalid_argument", format!("the request is not JSON: {e}")))?;
    // `owner portal-enrol-link`: a one-time Portal enrol link. The peer is
    // root (checked above), which is what the owner path means (RL-55); no
    // HTTP route can reach this socket.
    if let Some(want) = req.get("portal_link") {
        return portal_link(portal, want);
    }
    // `owner approval-device`: which Portal session may approve (FT-316)
    if let Some(want) = req.get("approval_device") {
        return approval_device(portal, want);
    }
    // `owner kora`: Tentacle keys, accepted only here (RL-55, FT-793)
    if let Some(want) = req.get("kora") {
        return crate::kora_svc::owner(kora, want);
    }
    // `owner show`: a read, for root only like every request here
    if let Some(id) = req.get("show") {
        let id = id.as_str().unwrap_or("");
        let path = req.get("path").and_then(Value::as_str);
        let schema = tron.reader().schema().clone();
        return tron
            .reader()
            .read(|v, _| match text_record(v, &*schema, id) {
                Some(it) => Ok(show_record(it)),
                None => flynnos_mcp::skills::show_procedure(v, &*schema, blobs, id, path),
            })
            .map(|shown| json!({"ok": true, "show": shown}))
            .map_err(|m| refuse("not_found", m));
    }
    // `owner backfill-status-links`: one batch of the missing text links a
    // request (FT-2023), so a run that stops part way is just run again
    let mut backfill = None;
    if let Some(want) = req.get("backfill_links") {
        let schema = tron.reader().schema().clone();
        let (missing, capped) = tron.reader().read(|v, _| {
            (
                missing_text_links(&*schema, v),
                capped_text_links(&*schema, v),
            )
        });
        let capped: Vec<Value> = capped
            .into_iter()
            .map(|(id, named)| json!({"id": display(id), "named": named}))
            .collect();
        let items: BTreeSet<u64> = missing.iter().map(|m| m.0).collect();
        let ops: Vec<Value> = missing
            .iter()
            .take(MAX_LINKS)
            .map(|(from, ty, to)| {
                json!({"op": "link", "from": display(*from), "type": ty, "to": display(*to),
                    "meta": {(TEXT_LINK_KEY): TEXT_LINK_VALUE}})
            })
            .collect();
        if want["apply"] != json!(true) || ops.is_empty() {
            return Ok(json!({
                "ok": true, "linked": 0, "remaining": missing.len(), "items": items.len(),
                "capped": capped,
            }));
        }
        backfill = Some((Value::Array(ops), missing.len(), capped));
    }
    let ops = match &backfill {
        Some((ops, ..)) => ops,
        None => req
            .get("ops")
            .filter(|o| o.is_array())
            .ok_or_else(|| refuse("invalid_argument", "the request needs an `ops` list"))?,
    };
    let schema = tron.reader().schema().clone();
    if let Some(id) = tron
        .reader()
        .read(|v, _| unpinned_confirm(v, &*schema, ops))
    {
        return Err(refuse(
            "invalid_argument",
            format!(
                "{id} is confirmed with the version you read: run `owner show {id}`, then \
                 `owner confirm {id} v:N` (in an ops file, set expected_version)"
            ),
        ));
    }
    let mut tag = [0u8; 8];
    OsRng.fill(&mut tag);
    let tag: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    let session = format!("cli:{KEY_ID}:{tag}");
    let cli = Principal::cli(OWNER_AGENT, session.clone());
    let who = tron
        .owner(&cli, &verifier.proof(&session))
        .ok_or_else(|| refuse("not_permitted", "no owner proof is configured"))?;
    let planned = tron.plan(&who, ops, None).map_err(|r| {
        json!({
            "ok": false, "code": r.lead.or_else(|| r.problems.first().map(|p| p.code)).unwrap_or("invalid_argument"),
            "message": format!("{} problem(s); nothing was written", r.problems.len()),
            "problems": r.problems.iter().map(|p| p.to_json()).collect::<Vec<_>>(),
        })
    })?;
    // an ops file has one key, whatever connection brings it: sent again
    // after the client stopped waiting, it is not applied twice (FT-1519)
    let key = match req.get("file_sha256").and_then(Value::as_str) {
        Some(h) if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
            format!("owner-file-{h}")
        }
        _ => format!("owner-{tag}"),
    };
    match tron.apply(&who, planned.n, &key) {
        Ok(Done::Applied(a)) => {
            let created: Vec<String> = a
                .committed
                .created
                .iter()
                .map(|(id, _)| display(*id))
                .collect();
            logging::info(
                "owner ops applied",
                &[
                    ("session", &session),
                    ("ops", &a.ops.to_string()),
                    ("created", &created.join(",")),
                ],
            );
            let mut reply = json!({
                "ok": true, "applied": a.ops, "created": created,
                "warnings": a.warnings, "session": session,
            });
            if let Some((batch, missing, capped)) = &backfill {
                reply["capped"] = json!(capped);
                let linked = batch.as_array().map_or(0, Vec::len);
                reply["linked"] = json!(linked);
                reply["remaining"] = json!(missing.saturating_sub(linked));
            }
            Ok(reply)
        }
        Ok(_) => Err(refuse(
            "conflict",
            "this file was already applied, so nothing was written again; to apply the same ops once more on purpose, change the file (a blank line is enough)",
        )),
        Err(ApplyErr::Failed { failure, .. }) => Err(json!({
            "ok": false, "code": failure.code,
            "message": failure.message,
            "problems": failure.problems.iter().map(|p| p.to_json()).collect::<Vec<_>>(),
        })),
        Err(ApplyErr::Refused(r)) => Err(json!({
            "ok": false, "code": "invalid_argument",
            "message": format!("{} problem(s); nothing was written", r.problems.len()),
            "problems": r.problems.iter().map(|p| p.to_json()).collect::<Vec<_>>(),
        })),
        Err(ApplyErr::NotFound) => Err(refuse("plan_not_found", "the plan was lost; try again")),
        Err(ApplyErr::Expired) => Err(refuse("plan_expired", "the plan expired; try again")),
    }
}

/// Mint the link and answer with it. The link is in this one reply and
/// nowhere else: not in the ledger, not in the log.
fn portal_link(portal: Option<&PortalAuth>, want: &Value) -> Result<Value, Value> {
    let Some(portal) = portal else {
        return Err(refuse(
            "portal_off",
            "Portal sign-in is off: set [portal] listen and hosts (the first name is the sign-in host) in the config, then restart the service",
        ));
    };
    let recovery = want["recovery"] == json!(true);
    let keep = want["keep_other_passkeys"] == json!(true);
    if keep && !recovery {
        return Err(refuse(
            "invalid_argument",
            "--keep-other-passkeys only applies with --recovery",
        ));
    }
    let kind = if recovery {
        LinkKind::Recovery
    } else {
        LinkKind::First
    };
    // this is the owner path: the peer was checked to be root
    let owner = OwnerPath::from_local_owner_cli();
    match portal.mint_link(&owner, kind, !keep) {
        Ok(link) => {
            logging::info(
                "owner portal enrol link minted",
                &[("kind", if recovery { "recovery" } else { "first" })],
            );
            Ok(json!({
                "ok": true,
                "link": link,
                "origin": portal.rp().origin(),
                "expires_in_s": flynnos_auth::portal_session::ENROL_LINK_TTL_MS / 1000,
                "kind": if recovery { "recovery" } else { "first" },
                "revokes_other_passkeys": recovery && !keep,
            }))
        }
        Err(AuthError::Portal(PortalError::AlreadyEnrolled)) => Err(refuse(
            "already_enrolled",
            "a passkey already exists: use --recovery to add a device or to get back in",
        )),
        Err(AuthError::Portal(e)) => Err(refuse("refused", e.code())),
        Err(AuthError::Unavailable) => Err(refuse(
            "unavailable",
            "the sign-in store cannot be read or written (see the service log)",
        )),
    }
}

/// Show, bind or clear the approval device. Session ids and labels only:
/// never a cookie.
fn approval_device(portal: Option<&PortalAuth>, want: &Value) -> Result<Value, Value> {
    let Some(portal) = portal else {
        return Err(refuse(
            "portal_off",
            "Portal sign-in is off: set [portal] listen and hosts (the first name is the sign-in host) in the config, then restart the service",
        ));
    };
    let unavailable = || {
        refuse(
            "unavailable",
            "the sign-in store cannot be read or written (see the service log)",
        )
    };
    // this is the owner path: the peer was checked to be root
    let owner = OwnerPath::from_local_owner_cli();
    if want["clear"] == json!(true) {
        let had = portal
            .approval_device_clear(&owner)
            .map_err(|_| unavailable())?;
        logging::info("owner approval device cleared", &[]);
        return Ok(json!({"ok": true, "cleared": had}));
    }
    if let Some(id) = want["bind"].as_str() {
        return match portal.approval_device_bind(&owner, id) {
            Ok(()) => {
                logging::info("owner approval device bound", &[("session", id)]);
                Ok(json!({"ok": true, "bound": id}))
            }
            Err(flynnos_portal_api::ApprovalFail::Approval(_)) => Err(refuse(
                "not_found",
                "no signed-in session has that id: run `owner approval-device` to list them",
            )),
            Err(flynnos_portal_api::ApprovalFail::Unavailable) => Err(unavailable()),
        };
    }
    let st = portal.approval_device_status().map_err(|_| unavailable())?;
    Ok(json!({
        "ok": true,
        "device": st.bound.map(|(id, live)| json!({"session": id, "signed_in": live})),
        "sessions": st.sessions.iter().map(|(id, label, source, seen)| json!({
            "id": id, "passkey": label, "source": source, "last_seen_ms": seen,
        })).collect::<Vec<_>>(),
    }))
}

/// What `owner approval-device` prints.
pub fn approval_device_text(r: &Value) -> String {
    let t = |v: &Value| clean(v.as_str().unwrap_or(""));
    if r.get("cleared").is_some() {
        return if r["cleared"] == json!(true) {
            "No session may approve power changes now (the binding is cleared).".into()
        } else {
            "No session was bound; nothing changed.".into()
        };
    }
    if r["bound"].is_string() {
        return format!(
            "Session {} is now the approval device: only it may open, approve or deny a power-equipment change, each with a fresh Face ID check. It stays bound until that session ends; signing in again on the phone needs a new binding.",
            t(&r["bound"])
        );
    }
    let mut out = match &r["device"] {
        Value::Object(d) if d.get("signed_in") == Some(&json!(true)) => format!(
            "Approval device: session {}.\n",
            t(d.get("session").unwrap_or(&Value::Null))
        ),
        Value::Object(d) => format!(
            "Approval device: session {}, which is no longer signed in (nobody can approve until a session is bound).\n",
            t(d.get("session").unwrap_or(&Value::Null))
        ),
        _ => "No approval device is bound: nobody can approve a power-equipment change.\n".into(),
    };
    let rows = r["sessions"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if rows.is_empty() {
        out.push_str("No Portal session is signed in. Sign in on the iPhone first.\n");
    } else {
        out.push_str("Signed-in sessions (the Security page shows the same id as \"This device\" on the phone):\n");
        for s in rows.iter().take(50) {
            out.push_str(&format!(
                "  {}  {}  from {}\n",
                t(&s["id"]),
                t(&s["passkey"]),
                t(&s["source"])
            ));
        }
        out.push_str("Bind one with: sudo flynnosd owner approval-device <session id>\n");
    }
    out
}

/// `owner kora`'s answer as lines for a person.
fn kora_text(r: &Value) -> String {
    let t = |v: &Value| clean(v.as_str().unwrap_or(""));
    let mut out = String::new();
    if let Some(m) = r["message"].as_str().filter(|m| !m.is_empty()) {
        out.push_str(&format!("{}\n", clean(m)));
    }
    out.push_str(&format!("Kora's own key: {}\n", t(&r["kora_key"])));
    let rows = r["keys"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if rows.is_empty() {
        out.push_str("No Tentacle has asked to join yet.\n");
    } else {
        out.push_str("Tentacle keys (compare the fingerprint with the one the Tentacle prints):\n");
        for k in rows.iter().take(100) {
            out.push_str(&format!(
                "  {}  {}  {}\n",
                t(&k["device"]),
                t(&k["fingerprint"]),
                t(&k["state"])
            ));
        }
        out.push_str(
            "Accept a waiting one with: sudo flynnosd owner kora accept <device> <fingerprint>\n",
        );
    }
    if let Some(grants) = r["grants"].as_array() {
        out.push_str(&grants_text(grants));
    }
    out
}

/// Watcher grants (FT-821) as lines for a person: each one's whole
/// fingerprint, watcher, subjects and scopes.
fn grants_text(grants: &[Value]) -> String {
    let t = |v: &Value| clean(v.as_str().unwrap_or(""));
    let list = |v: &Value| -> String {
        v.as_array()
            .map(|a| a.iter().map(&t).collect::<Vec<_>>().join(", "))
            .unwrap_or_default()
    };
    let mut out = String::new();
    if grants.is_empty() {
        out.push_str("No watcher has asked to report about other devices.\n");
        return out;
    }
    out.push_str("Watcher grants (a watcher reports about devices that can't run a Tentacle; it never acts on them):\n");
    for g in grants.iter().take(100) {
        out.push_str(&format!(
            "  {}  {}  {}\n",
            t(&g["watcher"]),
            t(&g["state"]),
            t(&g["fingerprint"])
        ));
        let subjects: Vec<String> = g["subjects"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|s| {
                let (d, n) = (t(&s["device"]), t(&s["name"]));
                if n.is_empty() {
                    d
                } else {
                    format!("{d} ({n})")
                }
            })
            .collect();
        out.push_str(&format!("      about: {}\n", subjects.join(", ")));
        out.push_str(&format!("      by: {}\n", list(&g["scopes"])));
    }
    out.push_str(
        "Accept a waiting one with: sudo flynnosd owner kora grant accept <watcher> <whole fingerprint>\n",
    );
    out
}

/// The live rule or instruction `id` names: the records whose text the
/// owner's confirm makes binding, with no digest of their own to name.
fn text_record<'v>(v: &'v View, schema: &dyn Schema, id: &str) -> Option<&'v ItemState> {
    let n = parse_id(schema, id).ok()?;
    v.items
        .get(&n)
        .filter(|it| !it.voided && [RULE, INSTRUCTION].contains(&it.kind.as_str()))
}

/// The first rule or instruction a `confirm` op names without saying which
/// version the owner read: it would confirm whatever is there by now.
fn unpinned_confirm(v: &View, schema: &dyn Schema, ops: &Value) -> Option<String> {
    ops.as_array()?
        .iter()
        .filter(|op| op["op"] == "confirm" && op["expected_version"].is_null())
        .find_map(|op| text_record(v, schema, op["id"].as_str()?).map(|it| display(it.id)))
}

/// What `owner show` answers for a rule or instruction.
fn show_record(it: &ItemState) -> Value {
    let fields: serde_json::Map<String, Value> = RECORD_FIELDS
        .iter()
        .filter_map(|f| Some(((*f).to_owned(), it.fields.get(*f)?.clone())))
        .collect();
    let state = it
        .fields
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("proposed");
    // an edit of a confirmed record puts it back to proposed; the hash of
    // the earlier yes stays on it
    let changed = state == "proposed" && it.fields.contains_key("confirmed_hash");
    json!({"record": it.kind, "id": display(it.id), "v": format!("v:{}", it.version),
        "state": state, "changed_since_confirmed": changed, "fields": fields})
}

/// The fields of a rule or an instruction the owner reads before he confirms.
pub(crate) const RECORD_FIELDS: &[&str] = &[
    "file",
    "code",
    "strength",
    "scope",
    "applies_to",
    "decisions",
    "goes_live",
    "text",
    "md",
];

/// [`show_text`] for a rule or an instruction: every field in full, hidden
/// characters written out.
fn record_text(s: &Value) -> String {
    use flynnos_records::procedure::visible;
    let mut hidden = false;
    let mut shown = |v: &Value| -> String {
        let raw = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        let mut out = String::new();
        for line in raw.split('\n') {
            // `visible` lets one leading byte-order mark pass unseen
            let (mut l, mut any) = visible(line);
            if line.starts_with('\u{feff}') {
                l.insert_str(0, "<U+FEFF>");
                any = true;
            }
            hidden |= any;
            out.push_str("\n  ");
            out.push_str(&l);
        }
        out
    };
    let word = |k: &str| clean(s[k].as_str().unwrap_or("-"));
    let (id, v, state) = (word("id"), word("v"), word("state"));
    let mut o = format!("{id} {v} ({state}): {}\n", word("record"));
    for f in RECORD_FIELDS {
        if let Some(x) = s["fields"].get(*f) {
            o.push_str(&format!("{f}:{}\n", shown(x)));
        }
    }
    if s["changed_since_confirmed"] == json!(true) {
        o.push_str("!!! changed since confirmed: your earlier yes does not cover this !!!\n");
    }
    if hidden {
        o.push_str("!!! hidden characters are shown as <U+XXXX>: do not confirm this !!!\n");
    }
    // no line to paste for text that must not be confirmed
    if state == "proposed" && !hidden {
        o.push_str(&format!(
            "to confirm exactly this: sudo flynnosd owner confirm {id} {v}\n"
        ));
    }
    o
}

// ---------------------------------------------------------------- client

/// `flynnosd owner …`.
pub fn run(ctx: &Ctx, cmd: &OwnerCmd) -> Result<u8, String> {
    if !is_owner_uid(flynnos_mcp::hub::euid()) {
        return Err(
            "`owner` takes local root only: run it with sudo (the owner proof for now is being root on this box)"
                .into(),
        );
    }
    if let OwnerCmd::BackfillStatusLinks { apply } = cmd {
        return backfill_status_links(&socket_path(&ctx.dirs.data), *apply);
    }
    let mut file_sha256 = None;
    let ops = match cmd {
        // handled above: it asks more than once
        OwnerCmd::BackfillStatusLinks { .. } => return Err("not an ops request".into()),
        OwnerCmd::AddCategory { code, label } => {
            json!([{"op": "add_category", "code": code, "label": label}])
        }
        OwnerCmd::Show { id, path } => {
            let mut req = json!({"v": 1, "show": id});
            if let Some(p) = path {
                req["path"] = json!(p);
            }
            let reply = send_request(&socket_path(&ctx.dirs.data), &req)?;
            if reply["ok"] != json!(true) {
                return Err(format!(
                    "{}: {}",
                    clean(reply["code"].as_str().unwrap_or("refused")),
                    clean(reply["message"].as_str().unwrap_or("refused"))
                ));
            }
            print!("{}", show_text(&reply["show"]));
            return Ok(0);
        }
        OwnerCmd::PortalEnrolLink {
            recovery,
            keep_other_passkeys,
        } => {
            let req = json!({"v": 1, "portal_link": {
                "recovery": recovery, "keep_other_passkeys": keep_other_passkeys}});
            let reply = send_request(&socket_path(&ctx.dirs.data), &req)?;
            if reply["ok"] != json!(true) {
                return Err(format!(
                    "{}: {}",
                    clean(reply["code"].as_str().unwrap_or("refused")),
                    clean(reply["message"].as_str().unwrap_or("refused"))
                ));
            }
            println!("{}", enrol_link_text(&reply));
            return Ok(0);
        }
        OwnerCmd::ApprovalDevice { bind, clear } => {
            let req = json!({"v": 1, "approval_device": {"bind": bind, "clear": clear}});
            let reply = send_request(&socket_path(&ctx.dirs.data), &req)?;
            if reply["ok"] != json!(true) {
                return Err(format!(
                    "{}: {}",
                    clean(reply["code"].as_str().unwrap_or("refused")),
                    clean(reply["message"].as_str().unwrap_or("refused"))
                ));
            }
            print!("{}", approval_device_text(&reply));
            return Ok(0);
        }
        OwnerCmd::Kora {
            what,
            device,
            fingerprint,
        } => {
            let req = json!({"v": 1, "kora": {
                "do": what, "device": device, "fingerprint": fingerprint}});
            let reply = send_request(&socket_path(&ctx.dirs.data), &req)?;
            if reply["ok"] != json!(true) {
                return Err(format!(
                    "{}: {}",
                    clean(reply["code"].as_str().unwrap_or("refused")),
                    clean(reply["message"].as_str().unwrap_or("refused"))
                ));
            }
            print!("{}", kora_text(&reply));
            return Ok(0);
        }
        OwnerCmd::Confirm { id, digest } => {
            let mut op = json!({"op": "confirm", "id": id});
            match digest {
                // a rule or instruction: the version `owner show` printed
                Some(d) if d.starts_with("v:") => op["expected_version"] = json!(d),
                Some(d) => op["digest"] = json!(d),
                None => {
                    let req = json!({"v": 1, "show": id});
                    let reply = send_request(&socket_path(&ctx.dirs.data), &req)?;
                    if reply["show"]["record"].is_string() {
                        let text = show_text(&reply["show"]);
                        print!("{text}");
                        println!(
                            "{}",
                            if text.contains("\nto confirm exactly this: ") {
                                "nothing was confirmed: read it, then run the line above"
                            } else {
                                "nothing was confirmed"
                            }
                        );
                        return Ok(1);
                    }
                }
            }
            json!([op])
        }
        OwnerCmd::Apply { file } => {
            let text =
                std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
            file_sha256 = Some(
                disc_sha256::sha256(text.as_bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
            );
            let v: Value = serde_json::from_str(&text)
                .map_err(|e| format!("{}: not JSON: {e}", file.display()))?;
            // a bare list of ops, or {"ops": [...]} like the MCP plan tool
            match v {
                Value::Array(_) => v,
                Value::Object(mut o) => o
                    .remove("ops")
                    .filter(Value::is_array)
                    .ok_or_else(|| format!("{}: needs a list of ops", file.display()))?,
                _ => return Err(format!("{}: needs a list of ops", file.display())),
            }
        }
    };
    let mut req = json!({"v": 1, "ops": ops});
    if let Some(h) = file_sha256 {
        req["file_sha256"] = json!(h);
    }
    let reply = send_request(&socket_path(&ctx.dirs.data), &req)?;
    // The answer comes from a socket in the service user's directory: print
    // it as plain, bounded text, never as terminal control codes.
    let text = |v: &Value| clean(v.as_str().unwrap_or(""));
    if reply["ok"] == json!(true) {
        let created: Vec<String> = reply["created"]
            .as_array()
            .map(|a| a.iter().map(&text).collect())
            .unwrap_or_default();
        println!(
            "applied {} op(s) as the owner (proof {KEY_ID}); created: {}",
            reply["applied"].as_u64().unwrap_or(0),
            if created.is_empty() {
                "nothing".into()
            } else {
                created.join(" ")
            }
        );
        return Ok(0);
    }
    let mut msg = format!(
        "{}: {}",
        if reply["code"].is_string() {
            text(&reply["code"])
        } else {
            "refused".into()
        },
        if reply["message"].is_string() {
            text(&reply["message"])
        } else {
            "refused".into()
        }
    );
    for p in reply["problems"].as_array().into_iter().flatten().take(50) {
        msg.push_str(&format!(
            "\n  {} {}: {}",
            text(&p["path"]),
            text(&p["code"]),
            text(&p["message"])
        ));
        if p["fix"].is_string() {
            msg.push_str(&format!("\n    fix: {}", text(&p["fix"])));
        }
    }
    Err(msg)
}

/// `owner backfill-status-links [apply]`: asks for one batch at a time,
/// with a line for each. Without `apply` it only counts.
fn backfill_status_links(socket: &Path, apply: bool) -> Result<u8, String> {
    let mut total = 0;
    let mut left = None;
    for batch in 1.. {
        let reply = send_request(socket, &json!({"v": 1, "backfill_links": {"apply": apply}}))?;
        if reply["ok"] != json!(true) {
            return Err(format!(
                "{}: {} ({total} link(s) were made before this; run it again to go on)",
                clean(reply["code"].as_str().unwrap_or("refused")),
                clean(reply["message"].as_str().unwrap_or("refused"))
            ));
        }
        let linked = reply["linked"].as_u64().unwrap_or(0);
        let remaining = reply["remaining"].as_u64().unwrap_or(0);
        // the same in every answer: said once, before anything else
        if batch == 1 {
            for c in reply["capped"].as_array().into_iter().flatten() {
                println!(
                    "{} names {} items; only the first {MAX_TEXT_LINKS} are linked",
                    clean(c["id"].as_str().unwrap_or("?")),
                    c["named"].as_u64().unwrap_or(0)
                );
            }
        }
        if !apply {
            println!(
                "{remaining} link(s) missing on {} item(s); nothing was written. To make them: sudo flynnosd owner backfill-status-links apply",
                reply["items"].as_u64().unwrap_or(0)
            );
            return Ok(0);
        }
        total += linked;
        if linked > 0 {
            println!("batch {batch}: {linked} link(s) made, {remaining} to go");
        }
        // a batch that did not shrink what is missing would run for ever
        if linked > 0 && left.is_some_and(|l| remaining >= l) {
            return Err(format!(
                "stopped: {remaining} link(s) still missing after {total} were made"
            ));
        }
        left = Some(remaining);
        if linked == 0 || remaining == 0 {
            break;
        }
    }
    println!("done: {total} link(s) made");
    Ok(0)
}

/// What `owner portal-enrol-link` prints: the link, how long it lives and what
/// using it does. The link is a secret: it appears once, here, on the
/// owner's terminal.
pub fn enrol_link_text(r: &Value) -> String {
    let text = |v: &Value| clean(v.as_str().unwrap_or(""));
    let minutes = r["expires_in_s"].as_u64().unwrap_or(0) / 60;
    let what = match (
        r["kind"].as_str(),
        r["revokes_other_passkeys"] == json!(true),
    ) {
        (Some("recovery"), true) => {
            "Using it signs out every session and removes every other passkey."
        }
        (Some("recovery"), false) => {
            "Using it signs out every other session and keeps the existing passkeys."
        }
        _ => "Using it enrols the first passkey.",
    };
    format!(
        "Open this link on the device to enrol (one time, {minutes} minutes):\n\n  {}/enrol#{}\n\n{what}\nAnyone with the link can enrol a passkey until it is used or expires: do not share it.",
        text(&r["origin"]),
        text(&r["link"]),
    )
}

/// `s` with every control character (escape codes, newlines, NULs) turned
/// into `?`, cut to 500 characters.
pub fn clean(s: &str) -> String {
    s.chars()
        .take(500)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Under `sudo` on macOS `$HOME` may be root's, but the service is the
/// user's launchd agent and its data is under that user's home: use the
/// invoking user's home (`SUDO_USER`). Linux root uses the system paths
/// (`/var/lib/flynnos`) whatever `$HOME` is, and an explicit `--data-dir`
/// or `FLYNNOS_DATA_DIR` always wins, so neither needs this.
pub fn sudo_home() -> Option<PathBuf> {
    let var = |k: &str| std::env::var(k).ok();
    sudo_home_for(
        cfg!(target_os = "macos"),
        flynnos_mcp::hub::euid() == 0,
        &var,
    )
}

fn sudo_home_for(macos: bool, root: bool, var: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if !macos || !root {
        return None;
    }
    let user = var("SUDO_USER")?;
    let ok = !user.is_empty()
        && user != "root"
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    ok.then(|| PathBuf::from("/Users").join(user))
}

/// What `owner show` prints: plain text. Every hidden character (zero
/// width, bidi, tag, private use, control) is written as `<U+XXXX>` under a
/// `!!!` banner, every file is either printed in full or named as not shown,
/// and anything that needs the owner's eye gets a `!!!` line.
pub fn show_text(s: &Value) -> String {
    use flynnos_records::procedure::visible;
    if s["record"].is_string() {
        return record_text(s);
    }
    let hidden = std::cell::Cell::new(false);
    let t = |v: &Value| -> String {
        let raw = match v {
            Value::String(x) => x.chars().take(500).collect(),
            Value::Null => "-".into(),
            other => other.to_string(),
        };
        let (out, any) = visible(&raw);
        if any {
            hidden.set(true);
        }
        out.replace(['\r', '\n'], " ")
    };
    let id = t(&s["id"]);
    let mut o = String::new();
    let mut warn = Vec::new();
    let fm = &s["front_matter"];
    o.push_str(&format!(
        "{id} {} ({}): {} version {}\n",
        t(&s["v"]),
        t(&s["state"]),
        t(&s["name"]),
        t(&s["version"])
    ));
    o.push_str(&format!("proposed by: {}\n", t(&s["proposed_by"])));
    let focus: Vec<String> = s["focus_on"]
        .as_array()
        .into_iter()
        .flatten()
        .map(&t)
        .collect();
    o.push_str(&format!(
        "brief names it for: {}\n",
        if focus.is_empty() {
            "nothing".into()
        } else {
            focus.join(", ")
        }
    ));
    let files: Vec<&Value> = s["files"].as_array().into_iter().flatten().collect();
    o.push_str("files:\n");
    for f in &files {
        o.push_str(&format!(
            "  {}  {} bytes  sha256 {}  {}\n",
            t(&f["path"]),
            t(&f["size"]),
            t(&f["sha256"]),
            t(&f["kind"])
        ));
    }
    if fm["ok"] == json!(true) {
        let keys: Vec<String> = ["name".to_owned(), "description".to_owned()]
            .into_iter()
            .chain(fm["other_keys"].as_array().into_iter().flatten().map(&t))
            .collect();
        o.push_str(&format!("front matter keys: {}\n", keys.join(", ")));
        o.push_str(&format!("description: {}\n", t(&fm["description"])));
        if !fm["catalogue"].is_null() {
            o.push_str(&format!("skills catalogue: {}\n", t(&fm["catalogue"])));
        }
    } else {
        warn.push(format!(
            "SKILL.md does not pass the check: {}",
            t(&fm["error"])
        ));
    }
    if fm["allowed_tools"] == json!(true) {
        warn.push(
            "allowed-tools is set: this skill asks to run tools without asking. Read it in SKILL.md below."
                .into(),
        );
    }
    if s["digest_matches_record"] != json!(true) {
        warn.push("the record's digest is not its manifest's: confirm will refuse it".into());
    }
    let mut not_shown = Vec::new();
    let mut body = String::new();
    for f in &files {
        let path = t(&f["path"]);
        // a file whose text is not printed here may have them too
        if f["hidden"] == json!(true) {
            hidden.set(true);
        }
        if let Some(p) = f["problem"].as_str()
            && f["kind"] != json!("refused")
        {
            warn.push(format!("{path}: {}", t(&json!(p))));
        }
        match f["kind"].as_str().unwrap_or("") {
            "text" if f["text"].is_string() => {
                body.push_str(&format!("----- {path} -----\n"));
                for (n, line) in f["text"].as_str().unwrap_or("").lines().enumerate() {
                    let (mut v, mut any) = visible(line);
                    // a byte-order mark may open a file, not a later line
                    if n > 0 && line.starts_with('\u{feff}') {
                        v.insert_str(0, "<U+FEFF>");
                        any = true;
                    }
                    if any {
                        hidden.set(true);
                    }
                    body.push_str(&v);
                    body.push('\n');
                }
                body.push_str(&format!("----- end of {path} -----\n"));
            }
            "refused" => {
                warn.push(format!(
                    "{path} cannot be shown ({}; {} bytes, sha256 {}): it is refused when served, do not confirm",
                    t(&f["problem"]),
                    t(&f["size"]),
                    t(&f["sha256"])
                ));
            }
            "listed" => {}
            _ => not_shown.push(path),
        }
    }
    if hidden.get() {
        warn.insert(
            0,
            "hidden characters (zero-width, bidi, tag, private-use or control) are shown as <U+XXXX>: do not confirm this".into(),
        );
    }
    for w in &warn {
        o.push_str(&format!("!!! {w} !!!\n"));
    }
    o.push_str(&body);
    for p in &not_shown {
        o.push_str(&format!(
            "NOT SHOWN: {p}: read with `sudo flynnosd owner show {id} {p}` before confirming\n"
        ));
    }
    if s["only"].is_string() {
        o.push_str(&format!(
            "(one file shown; `sudo flynnosd owner show {id}` shows them all)\n"
        ));
    }
    o.push_str(&format!("digest: {}\n", t(&s["digest"])));
    if !hidden.get() {
        o.push_str(&format!(
            "to confirm exactly this: sudo flynnosd owner confirm {id} {}\n",
            t(&s["digest"])
        ));
    }
    o
}

/// Send `ops`, read the answer.
pub fn send(socket: &Path, ops: &Value) -> Result<Value, String> {
    send_request(socket, &json!({"v": 1, "ops": ops}))
}

/// Send one request line, read the answer.
pub fn send_request(socket: &Path, req: &Value) -> Result<Value, String> {
    let mut s = UnixStream::connect(socket).map_err(|e| {
        format!(
            "cannot reach the service's owner socket {}: {e} (is flynnosd running?)",
            socket.display()
        )
    })?;
    s.set_read_timeout(Some(IO_TIMEOUT)).ok();
    s.set_write_timeout(Some(IO_TIMEOUT)).ok();
    // The service may answer and close before the request is written: a peer
    // that is not root is turned away before anything is read. The write
    // then fails (broken pipe) but the refusal is already waiting to be
    // read, so read it before giving up on the write's error.
    let sent = writeln!(s, "{req}");
    let mut line = String::new();
    let read = BufReader::new((&s).take(MAX_REPLY)).read_line(&mut line);
    match (sent, read) {
        (_, Ok(n)) if n > 0 => {
            serde_json::from_str(line.trim()).map_err(|e| format!("bad answer: {e}"))
        }
        (Err(e), _) => Err(format!("send failed: {e}")),
        (Ok(()), Err(e)) => Err(format!("no answer: {e}")),
        (Ok(()), Ok(_)) => Err("no answer: the service closed the socket".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_enrol_link_text_names_the_effect_and_stays_plain() {
        let first = json!({"ok": true, "link": "fos_el_abc", "origin": "https://p.example.test",
            "expires_in_s": 900, "kind": "first", "revokes_other_passkeys": false});
        let t = enrol_link_text(&first);
        assert!(t.contains("https://p.example.test/enrol#fos_el_abc"), "{t}");
        assert!(t.contains("15 minutes"), "{t}");
        assert!(t.contains("enrols the first passkey"), "{t}");
        let rec = json!({"ok": true, "link": "fos_el_abc", "origin": "https://p.example.test",
            "expires_in_s": 900, "kind": "recovery", "revokes_other_passkeys": true});
        assert!(enrol_link_text(&rec).contains("removes every other passkey"));
        let keep = json!({"ok": true, "link": "fos_el_abc", "origin": "https://p.example.test",
            "expires_in_s": 900, "kind": "recovery", "revokes_other_passkeys": false});
        assert!(enrol_link_text(&keep).contains("keeps the existing passkeys"));
        // a faked answer cannot put control codes on the screen
        let evil = json!({"ok": true, "link": "x\u{1b}[2J", "origin": "o\u{7}",
            "expires_in_s": 1, "kind": "first"});
        let t = enrol_link_text(&evil);
        assert!(!t.contains('\u{1b}') && !t.contains('\u{7}'), "{t:?}");
    }

    /// The owner reads where a rule applies before he confirms it.
    #[test]
    fn show_text_prints_where_a_rule_applies() {
        let s = json!({"record":"rule","id":"RL-1","v":"v:1","state":"proposed",
            "fields":{"text":"Check first","applies_to":["op:close+kind:build"]}});
        let o = show_text(&s);
        assert!(
            o.contains("applies_to:") && o.contains("op:close+kind:build"),
            "{o}"
        );
    }

    #[test]
    fn show_text_flags_allowed_tools_and_cleans_lines() {
        let s = json!({"id":"PRC-3","v":"v:1","state":"proposed","name":"orient","version":2,
            "proposed_by":"desk-a","focus_on":["build"],
            "files":[{"path":"SKILL.md","sha256":"ab","size":40,"kind":"text",
                "text":"---\nname: orient\n---\nhi \u{1b}[31mred \u{200B}x \u{E0041}"}],
            "digest":"sha256:cd","digest_matches_record":true,
            "front_matter":{"ok":true,"description":"d","other_keys":["allowed-tools"],"allowed_tools":true}});
        let o = show_text(&s);
        assert!(o.contains("!!! allowed-tools is set"), "{o}");
        assert!(
            o.contains("front matter keys: name, description, allowed-tools"),
            "{o}"
        );
        assert!(o.contains("SKILL.md  40 bytes"), "{o}");
        // hidden characters: no line to paste
        assert!(!o.contains("owner confirm PRC-3"), "{o}");
        assert!(o.contains("digest: sha256:cd"), "{o}");
        assert!(!o.contains('\u{1b}'), "{o}");
        assert!(!o.contains('\u{200B}') && !o.contains('\u{E0041}'), "{o}");
        assert!(o.contains("<U+001B>[31mred <U+200B>x <U+E0041>"), "{o}");
        assert!(o.contains("!!! hidden characters"), "{o}");
        assert!(!o.contains("NOT SHOWN"), "{o}");
        let bad = json!({"id":"PRC-4","front_matter":{"ok":false,"error":"no name"},
            "digest_matches_record":false,"files":[]});
        let o = show_text(&bad);
        assert!(o.contains("does not pass the check: no name"), "{o}");
        assert!(o.contains("confirm will refuse it"), "{o}");
        assert!(!o.contains("hidden characters"), "{o}");
    }

    #[test]
    fn show_text_prints_every_file_or_says_it_did_not() {
        let s = json!({"id":"PRC-5","digest":"sha256:ee","digest_matches_record":true,
            "front_matter":{"ok":true,"description":"d","other_keys":[]},
            "files":[
                {"path":"SKILL.md","sha256":"aa","size":3,"kind":"text","text":"one"},
                {"path":"references/notes.md","sha256":"bb","size":4,"kind":"text","text":"two\u{202E}"},
                {"path":"img.png","sha256":"cc","size":9,"kind":"refused","problem":"not UTF-8 text (no binary files)"},
                {"path":"big.md","sha256":"dd","size":9,"kind":"not_shown"},
                {"path":"lone.md","sha256":"ab","size":9,"kind":"text","text":"safe\rrm -rf\n"}]});
        let o = show_text(&s);
        assert!(
            o.contains("----- references/notes.md -----\ntwo<U+202E>"),
            "{o}"
        );
        assert!(
            o.contains("!!! img.png cannot be shown (not UTF-8 text (no binary files); 9 bytes, sha256 cc): it is refused when served, do not confirm !!!"),
            "{o}"
        );
        assert!(
            o.contains("NOT SHOWN: big.md: read with `sudo flynnosd owner show PRC-5 big.md` before confirming"),
            "{o}"
        );
        // a lone carriage return would let the terminal write over the text
        assert!(o.contains("safe<U+000D>rm -rf"), "{o}");
        assert!(o.contains("!!! hidden characters"), "{o}");
    }

    #[test]
    fn show_text_offers_no_confirm_line_for_hidden_characters() {
        let rule = |text: &str| {
            json!({"record":"rule","id":"RL-4","v":"v:2","state":"proposed",
                "fields":{"text":text}})
        };
        let o = show_text(&rule("one\ntwo"));
        assert!(o.contains("owner confirm RL-4 v:2"), "{o}");
        for text in ["one\u{200B}", "\u{feff}one", "one\n\u{feff}two"] {
            let o = show_text(&rule(text));
            assert!(o.contains("<U+"), "{o}");
            assert!(o.contains("!!! hidden characters"), "{o}");
            assert!(!o.contains("owner confirm"), "{o}");
        }
        let procedure = |text: &str| {
            json!({"id":"PRC-6","digest":"sha256:ee","digest_matches_record":true,
                "front_matter":{"ok":true,"description":"d","other_keys":[]},
                "files":[{"path":"SKILL.md","sha256":"aa","size":3,"kind":"text","text":text}]})
        };
        // one mark may open a file
        let o = show_text(&procedure("\u{feff}one\ntwo"));
        assert!(o.contains("owner confirm PRC-6 sha256:ee"), "{o}");
        let o = show_text(&procedure("one\n\u{feff}two"));
        assert!(o.contains("<U+FEFF>two"), "{o}");
        assert!(!o.contains("owner confirm"), "{o}");
        // a file that is only listed, or too big to print, is flagged too
        for kind in ["listed", "not_shown"] {
            let mut s = procedure("one");
            s["files"].as_array_mut().unwrap().push(json!(
                {"path":"references/a.md","sha256":"bb","size":4,"kind":kind,"hidden":true}));
            let o = show_text(&s);
            assert!(o.contains("!!! hidden characters"), "{o}");
            assert!(!o.contains("owner confirm"), "{o}");
        }
    }

    #[test]
    fn clean_strips_control_characters_and_length() {
        assert_eq!(clean("a\x1b[31mb\nc\0"), "a?[31mb?c?");
        assert_eq!(clean(&"x".repeat(900)).len(), 500);
    }

    #[test]
    fn sudo_home_is_the_invoking_users_on_macos_only() {
        let v = |k: &str| (k == "SUDO_USER").then(|| "ann".to_string());
        assert_eq!(
            sudo_home_for(true, true, &v),
            Some(PathBuf::from("/Users/ann"))
        );
        assert_eq!(sudo_home_for(false, true, &v), None);
        assert_eq!(sudo_home_for(true, false, &v), None);
        let bad = |_: &str| Some("../etc".to_string());
        assert_eq!(sudo_home_for(true, true, &bad), None);
        let root = |_: &str| Some("root".to_string());
        assert_eq!(sudo_home_for(true, true, &root), None);
        assert_eq!(sudo_home_for(true, true, &|_: &str| None), None);
    }
}
