//! The owner step-up routes (FT-466, RL-55): a fresh passkey check makes one
//! planned action Flynn's own, as the owner on the web.
//!
//! | route | body | what |
//! |---|---|---|
//! | `POST /api/v1/owner/begin` | a command envelope, mode `plan` | plan it as the owner on the web (a dry run), bind a passkey challenge to the plan's action digest, and return the plan, the digest and the WebAuthn request options |
//! | `POST /api/v1/owner/finish` | `{plan_id, idempotency_key, assertion}` | check the passkey answer against that action and apply the plan |
//!
//! | `POST /api/v1/owner/file` | `{blob}` | read only, no passkey: what is known about one stored file before it is forgotten (FT-1554): names, size, every place it is used, what blocks it |
//! | `GET /api/v1/owner/files` | | read only: the stored files that are on no item, with no bytes (FT-1554) |
//!
//! All need a signed-in session (the cookie, never an agent token) and pass
//! the same-origin guard of every write. Only a few actions plan at
//! all: confirming an asset, undoing an agent's change, adding, hiding or
//! showing a top-level ticket category, pinning or unpinning a Codex article
//! (FT-1557; the digest binds the article and the version shown) and answering an open question with
//! one of its choices or the owner's own words, forgetting one stored file (`forget_file`,
//! FT-1554; the digest binds the hash and every use) (TRON's `step_up::STEP_UP_OPS`; the digest binds the
//! question, the version read and the choice, FT-1262), and
//! accepting a device that waits for Flynn's yes (`accept_device`, FT-747: the
//! daemon turns it into TRON's one shared write, and the digest names the new
//! record and any older one it replaces);
//! anything else is refused before any challenge is made.
//!
//! What a reviewer should check:
//!
//! 1. The passkey challenge is bound to the session and to the digest of the
//!    exact plan (its ops, their targets and every version it read), and is
//!    single use and lives five minutes. An answer for one plan cannot apply
//!    another; a replay or a late answer is refused before anything runs.
//! 2. User verification is required, and only the passkey the session signed
//!    in with is offered or accepted.
//! 3. The principal that plans and applies carries that passkey's short
//!    id; TRON lets only that principal apply the plan and records role
//!    `owner`, channel `web` and the passkey's short id with the write.
//! 4. The command route (`/api/v1/command`) is unchanged: without a step-up a
//!    Portal session is a person, role `human`.

use crate::auth_routes::{AssertionBody, addr_key, bad, bytes, fail, read_json, request_options};
use crate::envelope::{CommandEnvelope, Mode};
use crate::gate::with_cookie;
use crate::routes::{ApiState, PeerAddr, admit, gated_unknown, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{AssertionAnswer, Principal, Stamp};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// The largest body a step-up route reads (a few ops, or one assertion).
pub const MAX_OWNER_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishBody {
    plan_id: String,
    idempotency_key: String,
    assertion: AssertionBody,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileBody {
    blob: String,
}

/// `POST /api/v1/owner/file`.
pub(crate) async fn file(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let (parts, body) = req.into_parts();
    let b: FileBody = match read_json(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if b.blob.len() != "blob:sha256:".len() + 64 {
        return bad("bad_request");
    }
    let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
    let commands = Arc::clone(&s.commands);
    let r = match blocking(move || commands.forget_read(&stamp, &b.blob)).await {
        Some(done) => reply(done.status, done.body),
        None => internal(),
    };
    with_cookie(r, &access)
}

/// `GET /api/v1/owner/files`.
pub(crate) async fn files(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
    let commands = Arc::clone(&s.commands);
    let r = match blocking(move || commands.unattached_files(&stamp)).await {
        Some(done) => reply(done.status, done.body),
        None => internal(),
    };
    with_cookie(r, &access)
}

/// Run a blocking runner call off the async threads.
async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Option<R> {
    tokio::task::spawn_blocking(f).await.ok()
}

fn internal() -> Response {
    reply(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "internal"}),
    )
}

fn plan_gone() -> Response {
    reply(
        StatusCode::NOT_FOUND,
        json!({"error": "plan_not_found", "message": "the plan was lost, expired or is not this session's; start again"}),
    )
}

/// `POST /api/v1/owner/begin`.
pub(crate) async fn begin(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(auth) = s.auth.clone() else {
        return with_cookie(
            reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
            &access,
        );
    };
    let addr = addr_key(req.headers(), req.extensions().get::<PeerAddr>().copied());
    let body = match axum::body::to_bytes(req.into_body(), MAX_OWNER_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return reply(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": "too_large", "max_bytes": MAX_OWNER_BYTES}),
            );
        }
    };
    let env = match CommandEnvelope::parse(&body) {
        Ok(e) if e.mode == Mode::Plan => e,
        Ok(_) => return bad("plan_only"),
        Err(e) => {
            return reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "bad_envelope", "message": e.to_string()}),
            );
        }
    };
    let who = access.principal.clone();
    let r = async {
        let a = Arc::clone(&auth);
        let w = who.clone();
        let passkey = match blocking(move || a.step_up_passkey_id(&w)).await {
            Some(Ok(c)) => c,
            Some(Err(e)) => return fail(e, false),
            None => return internal(),
        };
        let stamp = Stamp::new(Principal::Portal(who.clone()), None);
        let commands = Arc::clone(&s.commands);
        let planned = match blocking(move || commands.owner_plan(&stamp, &passkey, env)).await {
            Some(Ok(p)) => p,
            Some(Err(refusal)) => return reply(refusal.status, refusal.body),
            None => return internal(),
        };
        let a = Arc::clone(&auth);
        let action = planned.action.clone();
        let started = match blocking(move || a.step_up_begin(&who, &action, &addr)).await {
            Some(Ok(st)) => st,
            Some(Err(e)) => return fail(e, false),
            None => return internal(),
        };
        let mut body = planned.reply.body;
        if let Value::Object(m) = &mut body {
            m.insert("action".into(), json!(planned.action));
            m.insert("step_up".into(), request_options(&auth, &started, true));
        }
        reply(planned.reply.status, body)
    }
    .await;
    with_cookie(r, &access)
}

/// `POST /api/v1/owner/finish`.
pub(crate) async fn finish(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(auth) = s.auth.clone() else {
        return with_cookie(
            reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
            &access,
        );
    };
    let (parts, body) = req.into_parts();
    let addr = addr_key(&parts.headers, parts.extensions.get::<PeerAddr>().copied());
    let b: FinishBody = match read_json(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let k = &b.idempotency_key;
    if b.plan_id.len() > 32
        || !(8..=128).contains(&k.len())
        || !k.bytes().all(|c| c.is_ascii_graphic())
    {
        return bad("bad_request");
    }
    let (cid, ad, cd, sig) = match (
        bytes(&b.assertion.credential_id),
        bytes(&b.assertion.authenticator_data),
        bytes(&b.assertion.client_data_json),
        bytes(&b.assertion.signature),
    ) {
        (Ok(a), Ok(b), Ok(c), Ok(d)) => (a, b, c, d),
        _ => return bad("bad_request"),
    };
    let who = access.principal.clone();
    let r = async {
        let a = Arc::clone(&auth);
        let w = who.clone();
        let passkey = match blocking(move || a.step_up_passkey_id(&w)).await {
            Some(Ok(c)) => c,
            Some(Err(e)) => return fail(e, false),
            None => return internal(),
        };
        // the action this session's held plan stands for; no plan, no check
        let stamp = Stamp::new(Principal::Portal(who.clone()), None);
        let commands = Arc::clone(&s.commands);
        let (st2, plan_id) = (stamp.clone(), b.plan_id.clone());
        let action = match blocking(move || commands.owner_action(&st2, &passkey, &plan_id)).await {
            Some(Some(a)) => a,
            Some(None) => return plan_gone(),
            None => return internal(),
        };
        let a = Arc::clone(&auth);
        let challenge_id = b.assertion.challenge_id.clone();
        let proof = match blocking(move || {
            let answer = AssertionAnswer {
                challenge_id: &challenge_id,
                credential_id: &cid,
                authenticator_data: &ad,
                client_data_json: &cd,
                signature: &sig,
            };
            a.step_up_finish(&who, &action, &answer, &addr)
        })
        .await
        {
            Some(Ok(p)) => p,
            Some(Err(e)) => return fail(e, false),
            None => return internal(),
        };
        let commands = Arc::clone(&s.commands);
        let (plan_id, key) = (b.plan_id, b.idempotency_key);
        let a = Arc::clone(&auth);
        match blocking(move || commands.owner_apply(&stamp, proof, &plan_id, &key, a.now_ms()))
            .await
        {
            Some(done) => reply(done.status, done.body),
            None => internal(),
        }
    }
    .await;
    with_cookie(r, &access)
}
