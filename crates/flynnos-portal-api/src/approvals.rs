//! The physical OK page's routes (Portal stage 11, G1: FT-315, FT-316,
//! FT-318, FT-319; RL-55, RL-60).
//!
//! | route | body | what |
//! |---|---|---|
//! | `GET /api/v1/approvals` | | the changes waiting for Flynn (one line each) and whether this session is the approval device |
//! | `POST /api/v1/approvals/{id}/open` | `{}` | open one: its exact change (the ops parsed from the stored plan bytes), the agent's summary and case beside them, and one passkey request each for approve and deny |
//! | `POST /api/v1/approvals/{id}/approve` | `{assertion}` | a fresh Face ID answer over the approve challenge |
//! | `POST /api/v1/approvals/{id}/deny` | `{assertion}` | a fresh Face ID answer over the deny challenge |
//!
//! What a reviewer should check:
//!
//! 1. **Who.** Every route needs the session cookie (the gate refuses an
//!    agent bearer token on every Portal route), and the writes pass the
//!    same-origin guard. Open, approve and deny also need the session to be
//!    the approval device ([`flynnos_auth::approval::device`]): the one
//!    session Flynn bound on his iPhone through the owner path. The Mac's
//!    session, or any other, is refused with 403 `not_approval_device`. The
//!    library makes that check itself, inside the same lock section that
//!    reads and writes the record
//!    ([`ApprovalStore::update_on_device`]), so this layer cannot skip it
//!    and a binding cleared meanwhile cannot let a decision through.
//! 2. **What is shown.** Everything comes from the stored record, never from
//!    the request: the request carries only the record id. `ops` is parsed
//!    from the stored plan bytes (the bytes the signature is bound to); the
//!    agent's summary and case ride beside it, never in its place.
//! 3. **The signature.** Approve and deny each need a fresh, user-verified
//!    assertion by the passkey the approval device signed in with, over that
//!    decision's challenge (derived from the plan hash and the nonce made
//!    when the record was opened). Expired, replayed, wrong-key,
//!    wrong-challenge and cross-origin answers are refused by the library;
//!    a session is never an approval.
//! 4. **Nothing runs here.** Approving marks the record approved; the
//!    executor (not in this crate) consumes it with TRON's own digest.
//! 5. **The page rules.** These answers carry their own CSP
//!    (`default-src 'none'; frame-ancestors 'none'`) and `X-Frame-Options:
//!    DENY`, on top of what Caddy sends for the page itself.

use crate::auth::{AuthError, PortalAuth};
use crate::auth_routes::{AssertionBody, bytes, read_json};
use crate::gate::with_cookie;
use crate::routes::{ApiState, admit, gated_unknown, reply};
use axum::extract::{Path, Request, State};
use axum::response::Response;
use flynnos_auth::approval::{
    self, ApprovalAnswer, ApprovalChallenge, ApprovalError, ApprovalStore, ApprovalView, Decision,
    DeviceStore, PendingRow, device,
};
use flynnos_auth::portal_session::{OwnerPath, Portal, PortalPrincipal};
use flynnos_auth::store::StoreError;
use http::{HeaderValue, Method, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// Why an approval call did not go through.
#[derive(Debug)]
pub enum ApprovalFail {
    Approval(ApprovalError),
    /// A store could not be read or written (fail closed: 503).
    Unavailable,
}

impl From<ApprovalError> for ApprovalFail {
    fn from(e: ApprovalError) -> Self {
        ApprovalFail::Approval(e)
    }
}

impl From<AuthError> for ApprovalFail {
    fn from(_: AuthError) -> Self {
        ApprovalFail::Unavailable
    }
}

/// The pending list as the page gets it.
pub struct ApprovalList {
    pub pending: Vec<PendingRow>,
    /// An approval device is bound and its session is still signed in.
    pub device_bound: bool,
    /// This session is that device.
    pub this_device: bool,
}

/// An opened record and the two passkey requests for it.
pub struct OpenedApproval {
    pub view: ApprovalView,
    pub approve: ApprovalChallenge,
    pub deny: ApprovalChallenge,
    /// The only credential the approval device may sign with (base64url).
    pub credential_id: String,
}

/// What the approval device binding looks like to the owner CLI.
pub struct DeviceStatus {
    /// The bound session id, if any, and whether it is still signed in.
    pub bound: Option<(String, bool)>,
    /// The signed-in sessions (inside the session limits now): `(id,
    /// passkey label, source, last seen)`.
    pub sessions: Vec<(String, String, String, i64)>,
}

impl PortalAuth {
    fn approval_store(&self) -> ApprovalStore {
        ApprovalStore::new(self.dir.clone())
    }

    fn device_store(&self) -> DeviceStore {
        DeviceStore::new(self.dir.clone())
    }

    fn store_failed(&self, e: &StoreError) -> ApprovalFail {
        self.note("approval_store_error", &e.to_string());
        ApprovalFail::Unavailable
    }

    /// Audit a refusal: a session that is not the approval device gets its
    /// own line (`approval_refused`), anything else `event`.
    fn approval_refused(&self, who: &PortalPrincipal, event: &str, e: ApprovalError, id: &str) {
        if e == ApprovalError::NotApprovalDevice {
            self.note(
                "approval_refused",
                &format!("{} session={}", e.code(), who.session_id()),
            );
        } else {
            self.note(
                event,
                &format!("{} id={id} session={}", e.code(), who.session_id()),
            );
        }
    }

    /// The changes waiting for Flynn. Any signed-in session may see the
    /// one-line list (so the Mac can say "1 thing needs you, on the
    /// iPhone"); only the approval device can open one.
    pub fn approvals_list(&self, who: &PortalPrincipal) -> Result<ApprovalList, ApprovalFail> {
        let st = self.read()?;
        let book = self
            .approval_store()
            .read()
            .map_err(|e| self.store_failed(&e))?;
        let dev = self
            .device_store()
            .read()
            .map_err(|e| self.store_failed(&e))?;
        let now = self.now();
        let limits = self.session_limits();
        Ok(ApprovalList {
            pending: approval::list_pending(&book, who, now),
            device_bound: device::live(&dev, &st, limits, now).is_some(),
            this_device: device::require(&dev, &st, limits, who, now).is_ok(),
        })
    }

    /// Open record `id` on the approval device: the view and both requests.
    pub fn approval_open(
        &self,
        who: &PortalPrincipal,
        id: &str,
    ) -> Result<OpenedApproval, ApprovalFail> {
        let now = self.now();
        let rng = Arc::clone(&self.rng);
        let r = self
            .approval_store()
            .update_on_device(self.session_limits(), |b, dev| {
                // open checks the device first, so the credential is the
                // approval device's own
                let view = approval::open(b, id, who, dev, &*rng, now)?;
                let credential_id = Portal::session_credential(dev.portal, who)
                    .ok_or(ApprovalError::NotApprovalDevice)?;
                let approve = approval::challenge_for(b, id, who, Decision::Approve, now)?;
                let deny = approval::challenge_for(b, id, who, Decision::Deny, now)?;
                Ok::<_, ApprovalError>((view, approve, deny, credential_id))
            })
            .map_err(|e| self.store_failed(&e))?;
        match r {
            Ok((view, approve, deny, credential_id)) => {
                self.note("approval_opened", &format!("id={id}"));
                Ok(OpenedApproval {
                    view,
                    approve,
                    deny,
                    credential_id,
                })
            }
            Err(e) => {
                self.approval_refused(who, "approval_open_refused", e, id);
                Err(e.into())
            }
        }
    }

    /// Approve or deny record `id` with a fresh answer from the approval
    /// device's own passkey. Returns the record's state and, for an
    /// approval, until when the executor may use it.
    pub fn approval_decide(
        &self,
        who: &PortalPrincipal,
        id: &str,
        decision: Decision,
        answer: &ApprovalAnswer<'_>,
    ) -> Result<(&'static str, Option<i64>), ApprovalFail> {
        // the library checks the device and signs only with the passkey
        // this session signed in with (any other passkey, enrolled or a
        // synced copy elsewhere, is refused), under the store lock
        let now = self.now();
        let rp = self.rp().clone();
        let r = self
            .approval_store()
            .update_on_device(self.session_limits(), |b, dev| match decision {
                Decision::Approve => {
                    approval::approve(b, id, who, dev, answer, &rp, now).map(|ok| {
                        let used = (ok.passkey_id.clone(), ok.credential_id.clone());
                        (used, ok.new_counter, "approved", Some(ok.expires_ms))
                    })
                }
                Decision::Deny => {
                    approval::deny_signed(b, id, who, dev, answer, &rp, now).map(|ok| {
                        let used = (ok.passkey_id.clone(), ok.credential_id.clone());
                        (used, ok.new_counter, "denied", None)
                    })
                }
            })
            .map_err(|e| self.store_failed(&e))?;
        match r {
            Ok(((passkey_id, credential_id), counter, state, until)) => {
                // the passkey's counter moves on in the sign-in store (a
                // separate file, after the approval is saved)
                let saved = self.store.update(|st| {
                    let p = st
                        .passkeys
                        .iter_mut()
                        .find(|p| p.id == passkey_id && p.credential_id == credential_id);
                    if let Some(p) = p {
                        p.counter = p.counter.max(counter);
                        p.last_used = Some(p.last_used.unwrap_or(now).max(now));
                    }
                });
                if let Err(e) = saved {
                    self.note("store_error", &e.to_string());
                }
                self.note(
                    &format!("approval_{state}"),
                    &format!("id={id} passkey={passkey_id} session={}", who.session_id()),
                );
                Ok((state, until))
            }
            Err(e) => {
                let event = format!("approval_{}_failed", decision.as_str());
                self.approval_refused(who, &event, e, id);
                Err(e.into())
            }
        }
    }

    // ------------------------------------------- the owner path (FT-316)

    /// The binding and the sessions it could name, for
    /// `flynnosd owner approval-device`.
    pub fn approval_device_status(&self) -> Result<DeviceStatus, ApprovalFail> {
        let st = self.read()?;
        let dev = self
            .device_store()
            .read()
            .map_err(|e| self.store_failed(&e))?;
        let (limits, now) = (self.session_limits(), self.now());
        let live = device::live(&dev, &st, limits, now).is_some();
        Ok(DeviceStatus {
            bound: dev.device.as_ref().map(|d| (d.session_id.clone(), live)),
            // only sessions that could still sign a request: one past its
            // idle or age limit is still stored until the next sign-in
            // tidies it, but it is not signed in and cannot be bound
            sessions: st
                .sessions
                .iter()
                .filter(|s| limits.alive(s, now))
                .map(|s| {
                    let label = st
                        .passkey(&s.passkey_id)
                        .map(|p| p.label.clone())
                        .unwrap_or_default();
                    (s.id.clone(), label, s.source.clone(), s.last_seen)
                })
                .collect(),
        })
    }

    /// Bind session `session_id` as the approval device (the owner path).
    pub fn approval_device_bind(
        &self,
        owner: &OwnerPath,
        session_id: &str,
    ) -> Result<(), ApprovalFail> {
        let st = self.read()?;
        let now = self.now();
        // read before the store update: the auth lock is never taken while
        // the store lock is held (every other path takes it first, FT-1789)
        let limits = self.session_limits();
        let r = self
            .device_store()
            .update(|b| device::bind(owner, b, &st, limits, session_id, now))
            .map_err(|e| self.store_failed(&e))?;
        r?;
        self.note("approval_device_bound", &format!("session={session_id}"));
        Ok(())
    }

    /// Remove the binding (the owner path). True when there was one.
    pub fn approval_device_clear(&self, owner: &OwnerPath) -> Result<bool, ApprovalFail> {
        let had = self
            .device_store()
            .update(|b| device::clear(owner, b))
            .map_err(|e| self.store_failed(&e))?;
        if had {
            self.note("approval_device_cleared", "");
        }
        Ok(had)
    }
}

// ---------------------------------------------------------------- routes

/// The page rules on every approval answer, on top of Caddy's.
fn strict(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    r
}

fn fail(e: ApprovalFail) -> Response {
    let e = match e {
        ApprovalFail::Unavailable => {
            return reply(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": "approvals_unavailable"}),
            );
        }
        ApprovalFail::Approval(e) => e,
    };
    let (status, body) = match e {
        ApprovalError::NotApprovalDevice => (
            StatusCode::FORBIDDEN,
            json!({"error": "not_approval_device"}),
        ),
        ApprovalError::NotFound => (StatusCode::NOT_FOUND, json!({"error": "not_found"})),
        ApprovalError::Expired => (StatusCode::GONE, json!({"error": "expired"})),
        ApprovalError::WrongState(s) => (
            StatusCode::CONFLICT,
            json!({"error": "wrong_state", "state": s.as_str()}),
        ),
        ApprovalError::TooManyTries => (StatusCode::CONFLICT, json!({"error": "too_many_tries"})),
        // a passkey answer that did not pass: one plain answer, whatever
        // the reason (the reason is in the audit log, not in the reply)
        ApprovalError::Webauthn(_) | ApprovalError::UnknownCredential => {
            (StatusCode::UNAUTHORIZED, json!({"error": "failed"}))
        }
        // the stored plan no longer matches its hash, or cannot be shown:
        // never opened, never approved
        ApprovalError::PlanBytesMismatch
        | ApprovalError::BadPlan
        | ApprovalError::PlanNotCanonical
        | ApprovalError::PlanTooLarge => (StatusCode::CONFLICT, json!({"error": "plan_damaged"})),
        e => (StatusCode::BAD_REQUEST, json!({"error": e.code()})),
    };
    reply(status, body)
}

fn not_found() -> Response {
    reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
}

fn internal() -> Response {
    reply(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "internal"}),
    )
}

/// Run a blocking store call off the async threads.
async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Option<R> {
    tokio::task::spawn_blocking(f).await.ok()
}

fn options(auth: &PortalAuth, id: &str, c: &ApprovalChallenge, credential_id: &str) -> Value {
    json!({
        "challenge_id": id,
        "publicKey": {
            "challenge": c.challenge_b64,
            "rpId": auth.rp().rp_id(),
            "timeout": c.timeout_ms.max(0),
            "userVerification": c.user_verification,
            "allowCredentials": [{"type": "public-key", "id": credential_id}],
        },
    })
}

/// `GET /api/v1/approvals`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(auth) = s.auth.clone() else {
        return with_cookie(not_found(), &access);
    };
    let who = access.principal.clone();
    let r = match blocking(move || auth.approvals_list(&who)).await {
        Some(Ok(l)) => reply(
            StatusCode::OK,
            json!({
                "pending": l.pending,
                "device": {"bound": l.device_bound, "this_device": l.this_device},
            }),
        ),
        Some(Err(e)) => fail(e),
        None => internal(),
    };
    with_cookie(strict(r), &access)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideBody {
    assertion: AssertionBody,
}

/// `POST /api/v1/approvals/{id}/{open|approve|deny}`.
pub(crate) async fn act(
    State(s): State<ApiState>,
    Path((id, what)): Path<(String, String)>,
    req: Request,
) -> Response {
    if req.method() != Method::POST || !matches!(what.as_str(), "open" | "approve" | "deny") {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(auth) = s.auth.clone() else {
        return with_cookie(not_found(), &access);
    };
    let who = access.principal.clone();
    let (parts, body) = req.into_parts();
    let r = if what == "open" {
        let a = Arc::clone(&auth);
        let rid = id.clone();
        match blocking(move || a.approval_open(&who, &rid)).await {
            Some(Ok(o)) => reply(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "approval": o.view,
                    "approve": options(&auth, &id, &o.approve, &o.credential_id),
                    "deny": options(&auth, &id, &o.deny, &o.credential_id),
                }),
            ),
            Some(Err(e)) => fail(e),
            None => internal(),
        }
    } else {
        let decision = if what == "approve" {
            Decision::Approve
        } else {
            Decision::Deny
        };
        match read_json::<DecideBody>(&parts.headers, body).await {
            Err(r) => r,
            Ok(b) if b.assertion.challenge_id != id => crate::auth_routes::bad("bad_request"),
            Ok(b) => {
                let x = &b.assertion;
                match (
                    bytes(&x.credential_id),
                    bytes(&x.authenticator_data),
                    bytes(&x.client_data_json),
                    bytes(&x.signature),
                ) {
                    (Ok(cid), Ok(ad), Ok(cd), Ok(sig)) => {
                        match blocking(move || {
                            let answer = ApprovalAnswer {
                                credential_id: &cid,
                                authenticator_data: &ad,
                                client_data_json: &cd,
                                signature: &sig,
                            };
                            auth.approval_decide(&who, &id, decision, &answer)
                        })
                        .await
                        {
                            Some(Ok((state, until))) => reply(
                                StatusCode::OK,
                                json!({"ok": true, "state": state, "usable_until_ms": until}),
                            ),
                            Some(Err(e)) => fail(e),
                            None => internal(),
                        }
                    }
                    _ => crate::auth_routes::bad("bad_request"),
                }
            }
        }
    };
    with_cookie(strict(r), &access)
}
