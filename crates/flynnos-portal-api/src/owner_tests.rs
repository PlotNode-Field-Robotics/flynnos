//! The owner step-up routes end to end through the router (FT-466), with the
//! software authenticator standing in for Face ID / Touch ID and a recording
//! runner standing in for TRON. Synthetic data only.

use crate::test_support::{Rig, T0, phone, post, rq, send};
use crate::{CommandEnvelope, CommandReply, Commands, OwnerPlanned, router};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{DAY_MS, Principal, Role, STEP_UP_TTL_MS, Stamp, StepUp};
use flynnos_webauthn::b64;
use flynnos_webauthn::synth::Authenticator;
use http::StatusCode;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// What the runner was asked, in order.
#[derive(Default)]
struct Book {
    /// `(plan id, action, credential, session)` per owner plan.
    plans: Vec<(String, String, String, String)>,
    /// `(plan id, session, credential, action, at)` per owner apply.
    applied: Vec<(String, String, String, String, i64)>,
    /// The role of each ordinary command.
    runs: Vec<Role>,
}

#[derive(Default)]
struct Runner(Mutex<Book>);

fn session_of(who: &Stamp) -> String {
    match who.principal() {
        Principal::Portal(p) => p.session_id().to_string(),
        Principal::Agent(_) => panic!("an agent reached the runner"),
    }
}

impl Commands for Runner {
    fn reveal(
        &self,
        _who: &Stamp,
        proof: flynnos_auth::portal_session::StepUp,
        assets: &[crate::RevealAsset],
        _auth_now: i64,
    ) -> CommandReply {
        let want = crate::reveal_action(proof.session_id(), assets);
        assert_eq!(proof.action(), want);
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true, "read": assets.len()}),
        }
    }

    fn run(&self, who: &Stamp, _env: CommandEnvelope) -> CommandReply {
        self.0.lock().unwrap().runs.push(who.role());
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true}),
        }
    }

    fn owner_plan(
        &self,
        who: &Stamp,
        credential: &str,
        env: CommandEnvelope,
    ) -> Result<OwnerPlanned, CommandReply> {
        let target = env.ops[0]["id"].as_str().unwrap_or("").to_string();
        if target.is_empty() {
            return Err(CommandReply {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                body: json!({"error": "not_permitted"}),
            });
        }
        // one action per target, plain hex like TRON's digest
        let action = if target == "AS-1" { "a" } else { "b" }.repeat(64);
        let mut b = self.0.lock().unwrap();
        let id = format!("pl-{}", b.plans.len() + 1);
        b.plans.push((
            id.clone(),
            action.clone(),
            credential.to_string(),
            session_of(who),
        ));
        Ok(OwnerPlanned {
            action,
            reply: CommandReply {
                status: StatusCode::OK,
                body: json!({"ok": true, "plan_id": id, "preview": [{"op": "confirm", "id": target}]}),
            },
        })
    }

    fn owner_action(&self, who: &Stamp, credential: &str, plan_id: &str) -> Option<String> {
        let s = session_of(who);
        self.0
            .lock()
            .unwrap()
            .plans
            .iter()
            .find(|p| p.0 == plan_id && p.2 == credential && p.3 == s)
            .map(|p| p.1.clone())
    }

    fn owner_apply(
        &self,
        who: &Stamp,
        proof: StepUp,
        plan_id: &str,
        _key: &str,
        auth_now: i64,
    ) -> CommandReply {
        assert_eq!(proof.session_id(), session_of(who));
        // as the real runner does
        if !proof.fresh(auth_now) {
            return CommandReply {
                status: StatusCode::FORBIDDEN,
                body: json!({"error": "not_permitted"}),
            };
        }
        self.0.lock().unwrap().applied.push((
            plan_id.to_string(),
            proof.session_id().to_string(),
            proof.passkey_id().to_string(),
            proof.action().to_string(),
            proof.at_ms(),
        ));
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true, "applied": 1, "receipt": "rc-9"}),
        }
    }
}

fn confirm(id: &str) -> Value {
    json!({"v": 1, "mode": "plan", "ops": [{"op": "confirm", "id": id}], "idempotency_key": format!("k-plan-{id}")})
}

fn finish_body(plan_id: &str, opts: &Value, a: &mut Authenticator, rig: &Rig) -> Value {
    let ch = b64::decode(opts["step_up"]["publicKey"]["challenge"].as_str().unwrap()).unwrap();
    let x = a.assert(&rig.rp, &ch);
    json!({
        "plan_id": plan_id,
        "idempotency_key": "k-owner-apply-1",
        "assertion": {
            "challenge_id": opts["step_up"]["challenge_id"],
            "credential_id": b64::encode(&x.credential_id),
            "authenticator_data": b64::encode(&x.authenticator_data),
            "client_data_json": b64::encode(&x.client_data_json),
            "signature": b64::encode(&x.signature),
        },
    })
}

struct Setup {
    rig: Rig,
    app: Router,
    runner: Arc<Runner>,
    cookie: String,
    phone: Authenticator,
}

async fn setup() -> Setup {
    let rig = Rig::new();
    let runner = Arc::new(Runner::default());
    let app = router(rig.state().with_commands(runner.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    Setup {
        rig,
        app,
        runner,
        cookie,
        phone: phone(),
    }
}

impl Setup {
    async fn begin(&self, id: &str) -> Value {
        let r = send(
            &self.app,
            post("/api/v1/owner/begin", &confirm(id), Some(&self.cookie)),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        r.json()
    }

    async fn finish(&self, body: &Value) -> crate::test_support::Resp {
        send(
            &self.app,
            post("/api/v1/owner/finish", body, Some(&self.cookie)),
        )
        .await
    }

    fn applied(&self) -> usize {
        self.runner.0.lock().unwrap().applied.len()
    }
}

#[tokio::test]
async fn a_fresh_passkey_check_runs_the_planned_action_as_the_owner() {
    let mut s = setup().await;
    let opts = s.begin("AS-1").await;
    // the plan and the action it stands for, and the passkey request
    assert_eq!(opts["plan_id"], "pl-1");
    assert_eq!(opts["action"], "a".repeat(64));
    let pk = &opts["step_up"]["publicKey"];
    assert_eq!(pk["userVerification"], "required");
    assert_eq!(pk["timeout"], json!(STEP_UP_TTL_MS));
    let allow = pk["allowCredentials"].as_array().unwrap();
    assert_eq!(allow.len(), 1, "only the session's own passkey");
    let cred = b64::encode(b"phone-credential-id-0001");
    assert_eq!(allow[0]["id"], cred);
    // planned with that credential, on this session
    let (session, planned_cred) = {
        let b = s.runner.0.lock().unwrap();
        (b.plans[0].3.clone(), b.plans[0].2.clone())
    };
    // the runner is given the passkey's short id, never its credential id
    assert_ne!(planned_cred, cred);
    assert_eq!(s.applied(), 0, "nothing runs before the passkey");

    let body = finish_body("pl-1", &opts, &mut s.phone, &s.rig);
    let r = s.finish(&body).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["receipt"], "rc-9");
    let b = s.runner.0.lock().unwrap();
    assert_eq!(
        b.applied,
        vec![(
            "pl-1".to_string(),
            session,
            planned_cred,
            "a".repeat(64),
            T0
        )]
    );
    assert!(s.rig.audit_has("step_up session="));
}

#[tokio::test]
async fn a_step_up_still_applies_after_the_clock_jumped_ahead_and_back() {
    let mut s = setup().await;
    s.rig.advance(DAY_MS);
    s.rig.auth.now_ms();
    s.rig.advance(-DAY_MS);
    let opts = s.begin("AS-1").await;
    let body = finish_body("pl-1", &opts, &mut s.phone, &s.rig);
    let r = s.finish(&body).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(s.applied(), 1);
    // stamped on the sign-in clock, a day ahead of the wall clock
    assert_eq!(s.runner.0.lock().unwrap().applied[0].4, T0 + DAY_MS);
}

#[tokio::test]
async fn a_stale_passkey_answer_is_refused() {
    let mut s = setup().await;
    let opts = s.begin("AS-1").await;
    let body = finish_body("pl-1", &opts, &mut s.phone, &s.rig);
    s.rig.advance(STEP_UP_TTL_MS + 1);
    let r = s.finish(&body).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert_eq!(r.json()["error"], "failed");
    assert_eq!(s.applied(), 0);
}

#[tokio::test]
async fn a_passkey_answer_for_action_a_cannot_run_action_b() {
    let mut s = setup().await;
    let a = s.begin("AS-1").await;
    let _b = s.begin("AS-2").await;
    // the answer to A's challenge, sent to finish plan B
    let body = finish_body("pl-2", &a, &mut s.phone, &s.rig);
    let r = s.finish(&body).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert_eq!(s.applied(), 0);
    // and A's challenge is used up by the try
    let mut again = body.clone();
    again["plan_id"] = json!("pl-1");
    assert_eq!(s.finish(&again).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(s.applied(), 0);
}

#[tokio::test]
async fn a_replayed_passkey_answer_is_refused() {
    let mut s = setup().await;
    let opts = s.begin("AS-1").await;
    let body = finish_body("pl-1", &opts, &mut s.phone, &s.rig);
    assert_eq!(s.finish(&body).await.status, StatusCode::OK);
    let r = s.finish(&body).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert_eq!(s.applied(), 1, "it ran once");
}

#[tokio::test]
async fn a_plan_that_is_not_this_sessions_is_not_found_and_nothing_is_checked() {
    let mut s = setup().await;
    let opts = s.begin("AS-1").await;
    let body = finish_body("pl-7", &opts, &mut s.phone, &s.rig);
    let r = s.finish(&body).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    assert_eq!(s.applied(), 0);
}

#[tokio::test]
async fn begin_takes_a_plan_envelope_and_the_runners_refusal_makes_no_challenge() {
    let s = setup().await;
    let apply = json!({"v": 1, "mode": "apply", "ops": [{"op": "confirm", "id": "AS-1"}], "idempotency_key": "k-12345678"});
    let r = send(&s.app, post("/api/v1/owner/begin", &apply, Some(&s.cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    // an op the runner refuses (TRON refuses everything but the two actions)
    let other = json!({"v": 1, "mode": "plan", "ops": [{"op": "create", "kind": "task"}], "idempotency_key": "k-12345678"});
    let r = send(&s.app, post("/api/v1/owner/begin", &other, Some(&s.cookie))).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    assert!(r.json().get("step_up").is_none(), "no challenge was made");
}

#[tokio::test]
async fn without_a_step_up_the_session_stays_a_person() {
    let s = setup().await;
    let r = send(
        &s.app,
        rq("POST", "/api/v1/command")
            .header("cookie", &s.cookie)
            .header("content-type", "application/json")
            .body(Body::from(confirm("AS-1").to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let b = s.runner.0.lock().unwrap();
    assert_eq!(b.runs, vec![Role::Human]);
    assert!(b.applied.is_empty() && b.plans.is_empty());
}

#[tokio::test]
async fn an_agent_token_cannot_reach_the_step_up() {
    let s = setup().await;
    let bearer = format!("Bearer fos_at_{}", "A".repeat(43));
    for path in ["/api/v1/owner/begin", "/api/v1/owner/finish"] {
        for cookie in [None, Some(s.cookie.as_str())] {
            let mut b = rq("POST", path)
                .header("authorization", &bearer)
                .header("content-type", "application/json");
            if let Some(c) = cookie {
                b = b.header("cookie", c);
            }
            let r = send(
                &s.app,
                b.body(Body::from(confirm("AS-1").to_string())).unwrap(),
            )
            .await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}");
        }
    }
    let b = s.runner.0.lock().unwrap();
    assert!(b.plans.is_empty() && b.applied.is_empty());
}

fn accept_device(id: &str) -> Value {
    json!({"v": 1, "mode": "plan", "idempotency_key": "k-plan-dev",
        "ops": [{"op": "accept_device", "id": id, "expected_version": "v:1"}]})
}

#[tokio::test]
async fn accepting_a_device_needs_this_sessions_fresh_passkey_and_no_agent_token() {
    let mut s = setup().await;
    // signed out, and with an agent token (alone or beside the cookie): refused
    let bearer = format!("Bearer fos_at_{}", "A".repeat(43));
    for path in ["/api/v1/owner/begin", "/api/v1/owner/finish"] {
        let r = send(&s.app, post(path, &accept_device("DV-1"), None)).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}");
        for cookie in [None, Some(s.cookie.as_str())] {
            let mut b = rq("POST", path)
                .header("authorization", &bearer)
                .header("content-type", "application/json");
            if let Some(c) = cookie {
                b = b.header("cookie", c);
            }
            let r = send(
                &s.app,
                b.body(Body::from(accept_device("DV-1").to_string()))
                    .unwrap(),
            )
            .await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}");
        }
    }
    assert!(s.runner.0.lock().unwrap().plans.is_empty());
    // a session whose passkey check is stale cannot finish it
    let r = send(
        &s.app,
        post(
            "/api/v1/owner/begin",
            &accept_device("DV-1"),
            Some(&s.cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let opts = r.json();
    let body = finish_body("pl-1", &opts, &mut s.phone, &s.rig);
    s.rig.advance(STEP_UP_TTL_MS + 1);
    let r = s.finish(&body).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert_eq!(s.applied(), 0);
}

/// A reveal begins for a set, and the answer reads that set and no other.
#[tokio::test]
async fn a_passkey_check_reveals_only_the_set_it_was_asked_for() {
    let mut s = setup().await;
    let set = json!([{"id": "AS-1", "version": "v:2"}]);
    let other = json!([{"id": "AS-2", "version": "v:2"}]);
    let path = "/api/v1/owner/reveal/begin";
    let begin = |assets: &Value| post(path, &json!({"assets": assets}), Some(&s.cookie));
    let a = send(&s.app, begin(&set)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let b = send(&s.app, begin(&set)).await;
    let answer = |opts: &Value, assets: &Value, phone: &mut Authenticator, rig: &Rig| {
        let mut body = finish_body("pl-0", opts, phone, rig);
        json!({"assets": assets, "assertion": body["assertion"].take()})
    };
    let wrong = answer(&a.json(), &other, &mut s.phone, &s.rig);
    let path = "/api/v1/owner/reveal/finish";
    let r = send(&s.app, post(path, &wrong, Some(&s.cookie))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    let right = answer(&b.json(), &set, &mut s.phone, &s.rig);
    let r = send(&s.app, post(path, &right, Some(&s.cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["read"], 1);
    // once
    let r = send(&s.app, post(path, &right, Some(&s.cookie))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
}
