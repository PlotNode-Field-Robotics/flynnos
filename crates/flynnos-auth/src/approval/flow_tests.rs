//! The approval flow end to end, with the software authenticator (synthetic
//! keys, names and plans only; no real device data).

use super::*;
use crate::leak_scan::{scan_json, token_shaped};
use crate::portal_session::{
    AgentPrincipal, LinkKind, OwnerPath, Portal, PortalConfig, PortalPrincipal, PortalState,
    Principal, RegistrationAnswer, RequestCreds, RouteRefusal, Stamp,
};
use crate::store::AuthDir;
use crate::{CounterRng, secret};
use flynnos_webauthn::synth::{Assertion, Authenticator, Fmt};
use flynnos_webauthn::{Error as WaError, RelyingParty, b64};

const NOW: i64 = 10_000_000;
const ADDR: &str = "192.0.2.10";
const MODEL: &str = "test-model-1";

fn rp() -> RelyingParty {
    RelyingParty::new("portal.example.test", "https://portal.example.test").unwrap()
}

/// Flynn's enrolled phone, his signed-in session, and an empty book.
struct World {
    portal: Portal,
    st: PortalState,
    rng: CounterRng,
    phone: Authenticator,
    me: PortalPrincipal,
    book: ApprovalBook,
}

fn world() -> World {
    let mut cfg = PortalConfig::new(rp());
    cfg.per_addr_burst = 1000;
    let rng = CounterRng::default();
    let mut portal = Portal::new(cfg, &rng);
    let mut st = PortalState::default();
    let link = portal
        .mint_enrol_link(
            &OwnerPath::from_local_owner_cli(),
            &mut st,
            &rng,
            LinkKind::First,
            false,
            NOW,
        )
        .unwrap();
    let phone = Authenticator::ed25519(1, b"approval-test-credential-01");
    let i = portal.begin_enrol(&st, &link, &rng, NOW, ADDR).unwrap();
    let r = phone.register(&rp(), &b64::decode(&i.challenge_b64).unwrap(), Fmt::None);
    let signed = portal
        .finish_enrol(
            &mut st,
            &link,
            &RegistrationAnswer {
                challenge_id: &i.id,
                client_data_json: &r.client_data_json,
                attestation_object: &r.attestation_object,
            },
            "test phone",
            &rng,
            NOW,
            ADDR,
        )
        .unwrap();
    let set = signed.set_cookie();
    let cookie = set.split(';').next().unwrap().to_string();
    let me = portal
        .authenticate(
            &st,
            &RequestCreds {
                cookie: Some(&cookie),
                authorization: None,
            },
            NOW,
        )
        .unwrap()
        .principal;
    World {
        portal,
        st,
        rng,
        phone,
        me,
        book: ApprovalBook::default(),
    }
}

fn agent() -> Principal {
    Principal::Agent(AgentPrincipal::new("code").unwrap())
}

fn case() -> SafetyCase {
    SafetyCase {
        equipment: "Inverter A".into(),
        setting: "battery charge current limit".into(),
        old_value: "40 A".into(),
        new_value: "30 A".into(),
        why: "The battery bank runs warm in the afternoon.".into(),
        hazards: "Slower charging on cloudy days.\nNo risk to the loads.".into(),
        rollback: "Set it back to 40 A from the same page.".into(),
        citations: vec!["Inverter A manual p. 12".into(), "FT-1".into()],
    }
}

/// A synthetic plan's hash, as TRON would make it for its digest.
fn plan(n: u32) -> String {
    plan_hash(format!(r#"{{"device_ops":[{{"device":"inverter-a","n":{n}}}]}}"#).as_bytes())
}

fn propose_plan(w: &mut World, plan_hash: &str, now: i64) -> String {
    propose(
        &mut w.book,
        &agent(),
        MODEL,
        ChangeClass::PowerEquipment,
        plan_hash,
        "Set Inverter A charge current from 40 A to 30 A",
        &case(),
        &w.rng,
        now,
    )
    .unwrap()
    .id
}

fn opened(w: &mut World, plan_hash: &str, now: i64) -> String {
    let id = propose_plan(w, plan_hash, now);
    open(&mut w.book, &id, &w.me, &w.rng, now).unwrap();
    id
}

/// The phone signs record `id`'s challenge.
fn sign(w: &mut World, id: &str, now: i64) -> Assertion {
    let c = challenge(&w.book, id, &w.me, now).unwrap();
    assert_eq!(c.user_verification, "required");
    w.phone
        .assert(&rp(), &b64::decode(&c.challenge_b64).unwrap())
}

fn answer(x: &Assertion) -> ApprovalAnswer<'_> {
    ApprovalAnswer {
        credential_id: &x.credential_id,
        authenticator_data: &x.authenticator_data,
        client_data_json: &x.client_data_json,
        signature: &x.signature,
    }
}

fn submit(w: &mut World, id: &str, x: &Assertion, now: i64) -> Result<Approved, ApprovalError> {
    let r = approve(
        &mut w.book,
        id,
        &w.me,
        &answer(x),
        &rp(),
        &w.st.passkeys,
        now,
    );
    if let Ok(ok) = &r {
        assert!(note_passkey_use(&mut w.st, ok, now));
    }
    r
}

fn approved(w: &mut World, plan_hash: &str, now: i64) -> String {
    let id = opened(w, plan_hash, now);
    let x = sign(w, &id, now);
    submit(w, &id, &x, now).unwrap();
    id
}

fn state(w: &World, id: &str) -> ApprovalState {
    w.book.get(id).unwrap().state
}

// ------------------------------------------------------------- who may

#[test]
fn an_agent_can_never_open_or_approve() {
    let w = world();
    // The only door to open/approve/deny is a PortalPrincipal, which only
    // `Portal::authenticate` makes, from the session cookie. An agent's
    // bearer token never becomes one, alone, beside a cookie, or smuggled
    // into the cookie.
    let token = format!("{}{}", secret::ACCESS, "B".repeat(43));
    let bearer = format!("Bearer {token}");
    let smuggled = format!("__Host-session={token}");
    for creds in [
        RequestCreds {
            cookie: None,
            authorization: Some(&bearer),
        },
        RequestCreds {
            cookie: Some(&smuggled),
            authorization: None,
        },
    ] {
        assert_eq!(
            w.portal.authenticate(&w.st, &creds, NOW).err(),
            Some(RouteRefusal::AgentCredentialOnPortalRoute)
        );
    }
    // A Portal session's secret shape that is not a live session: refused.
    let fake = format!("__Host-session=fos_ps_{}", "C".repeat(43));
    assert_eq!(
        w.portal
            .authenticate(
                &w.st,
                &RequestCreds {
                    cookie: Some(&fake),
                    authorization: None
                },
                NOW
            )
            .err(),
        Some(RouteRefusal::BadCredential)
    );
}

#[test]
fn an_agent_cannot_self_approve_with_its_own_key() {
    let mut w = world();
    let id = opened(&mut w, &plan(1), NOW);
    // the agent has a key of its own (not an enrolled passkey) and even a
    // Flynn session's door: still no approval
    let mut own = Authenticator::ed25519(9, b"agent-made-credential-09");
    let c = challenge(&w.book, &id, &w.me, NOW).unwrap();
    let x = own.assert(&rp(), &b64::decode(&c.challenge_b64).unwrap());
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::UnknownCredential)
    );
    // signing with another key under the enrolled credential id fails too
    w.phone.sign_with_other_key = true;
    let x = sign(&mut w, &id, NOW);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::BadSignature))
    );
    assert_eq!(state(&w, &id), ApprovalState::Opened);
    assert_eq!(
        consume(&mut w.book, &id, &plan(1), NOW),
        Err(ApprovalError::WrongState(ApprovalState::Opened))
    );
}

#[test]
fn flynn_origin_is_refused_by_propose() {
    let mut w = world();
    let flynn = Principal::Portal(w.me.clone());
    assert_eq!(
        propose(
            &mut w.book,
            &flynn,
            MODEL,
            ChangeClass::PowerEquipment,
            &plan(1),
            "Set Inverter A charge current",
            &case(),
            &w.rng,
            NOW,
        ),
        Err(ApprovalError::OwnerActionNeedsNoApproval)
    );
    assert_eq!(
        ApprovalError::OwnerActionNeedsNoApproval.code(),
        "owner_action_needs_no_approval"
    );
    // and a class that does not need the OK is refused for agents too
    assert_eq!(
        propose(
            &mut w.book,
            &agent(),
            MODEL,
            ChangeClass::Ordinary,
            &plan(1),
            "Restart the reader",
            &case(),
            &w.rng,
            NOW,
        ),
        Err(ApprovalError::NotGated)
    );
    assert!(w.book.records.is_empty());
    assert!(!needs_approval(&flynn, ChangeClass::PowerEquipment));
    assert!(needs_approval(&agent(), ChangeClass::PowerEquipment));
    assert!(!needs_approval(&agent(), ChangeClass::Ordinary));
    assert!(needs_approval(
        &agent(),
        ChangeClass::from_risk_code("EG4").unwrap()
    ));
    assert_eq!(
        ChangeClass::from_risk_code("EG5"),
        Err(ApprovalError::UnknownRiskCode)
    );
}

#[test]
fn proposed_by_cannot_be_flynn() {
    let mut w = world();
    assert!(AgentPrincipal::new("flynn").is_none());
    assert!(AgentPrincipal::new("FLYNN").is_none());
    for model in ["flynn", "Flynn", "", "a model", "m\u{200b}"] {
        assert_eq!(
            propose(
                &mut w.book,
                &agent(),
                model,
                ChangeClass::PowerEquipment,
                &plan(1),
                "Set Inverter A charge current",
                &case(),
                &w.rng,
                NOW,
            ),
            Err(ApprovalError::BadProposer),
            "{model:?}"
        );
    }
    // what the agent says about itself is never the proposer
    let stamp = Stamp::new(agent(), Some("flynn"));
    let id = propose(
        &mut w.book,
        stamp.principal(),
        MODEL,
        ChangeClass::PowerEquipment,
        &plan(1),
        "Set Inverter A charge current",
        &case(),
        &w.rng,
        NOW,
    )
    .unwrap()
    .id;
    let by = &w.book.get(&id).unwrap().proposed_by;
    assert_eq!(by.agent, "code");
    assert_eq!(by.model, MODEL);
}

// ------------------------------------------------------------- the case

#[test]
fn no_case_no_record() {
    let mut w = world();
    let try_case = |w: &mut World, c: SafetyCase| {
        propose(
            &mut w.book,
            &agent(),
            MODEL,
            ChangeClass::PowerEquipment,
            &plan(1),
            "Set Inverter A charge current",
            &c,
            &w.rng,
            NOW,
        )
    };
    type Edit = fn(&mut SafetyCase);
    let edits: [(&str, Edit); 9] = [
        ("equipment", |c| c.equipment.clear()),
        ("setting", |c| c.setting = "   ".into()),
        ("old_value", |c| c.old_value.clear()),
        ("new_value", |c| c.new_value.clear()),
        ("why", |c| c.why = "\n".into()),
        ("hazards", |c| c.hazards.clear()),
        ("rollback", |c| c.rollback.clear()),
        ("citations", |c| c.citations.clear()),
        ("citations", |c| c.citations.push(" ".into())),
    ];
    for (field, edit) in edits {
        let mut c = case();
        edit(&mut c);
        assert_eq!(
            try_case(&mut w, c),
            Err(ApprovalError::BadCase(field)),
            "{field}"
        );
    }
    // caps, control characters, and pasted secrets
    let mut c = case();
    c.equipment = "x".repeat(MAX_SHORT_FIELD + 1);
    assert_eq!(
        try_case(&mut w, c),
        Err(ApprovalError::BadCase("equipment"))
    );
    let mut c = case();
    c.setting = "a\nb".into();
    assert_eq!(try_case(&mut w, c), Err(ApprovalError::BadCase("setting")));
    let mut c = case();
    c.why = "x".repeat(MAX_LONG_FIELD + 1);
    assert_eq!(try_case(&mut w, c), Err(ApprovalError::BadCase("why")));
    let mut c = case();
    c.citations = vec!["c".into(); MAX_CITATIONS + 1];
    assert_eq!(
        try_case(&mut w, c),
        Err(ApprovalError::BadCase("citations"))
    );
    let mut c = case();
    c.rollback = format!("use fos_at_{}", "A".repeat(43));
    assert_eq!(try_case(&mut w, c), Err(ApprovalError::BadCase("rollback")));
    // and the summary and plan hash
    assert_eq!(
        propose(
            &mut w.book,
            &agent(),
            MODEL,
            ChangeClass::PowerEquipment,
            &plan(1),
            "",
            &case(),
            &w.rng,
            NOW,
        ),
        Err(ApprovalError::BadSummary)
    );
    for bad in ["", "abc", &plan(1).to_uppercase(), &format!("{}0", plan(1))] {
        assert_eq!(
            propose(
                &mut w.book,
                &agent(),
                MODEL,
                ChangeClass::PowerEquipment,
                bad,
                "Set Inverter A charge current",
                &case(),
                &w.rng,
                NOW,
            ),
            Err(ApprovalError::BadPlanHash),
            "{bad}"
        );
    }
    assert!(w.book.records.is_empty(), "nothing was recorded");
    // the full case is accepted and stored trimmed
    let mut c = case();
    c.equipment = "  Inverter A  ".into();
    let id = try_case(&mut w, c).unwrap().id;
    assert_eq!(w.book.get(&id).unwrap().case.equipment, "Inverter A");
}

#[test]
fn the_same_live_proposal_returns_the_same_record() {
    let mut w = world();
    let a = propose_plan(&mut w, &plan(1), NOW);
    let again = propose(
        &mut w.book,
        &agent(),
        MODEL,
        ChangeClass::PowerEquipment,
        &plan(1),
        "  Set Inverter A charge current from 40 A to 30 A ",
        &case(),
        &w.rng,
        NOW + 1,
    )
    .unwrap();
    assert_eq!(again.id, a);
    assert!(again.existing);
    assert_eq!(w.book.records.len(), 1);
    // another plan is another record
    let b = propose_plan(&mut w, &plan(2), NOW);
    assert_ne!(a, b);
    // once the first is closed, the same plan makes a new record
    deny(&mut w.book, &a, &w.me, NOW).unwrap();
    let c = propose_plan(&mut w, &plan(1), NOW);
    assert_ne!(c, a);
    // too many live proposals are refused
    for n in 3..(MAX_LIVE as u32 + 1) {
        propose_plan(&mut w, &plan(n), NOW);
    }
    assert_eq!(
        propose(
            &mut w.book,
            &agent(),
            MODEL,
            ChangeClass::PowerEquipment,
            &plan(999),
            "Set Inverter A charge current",
            &case(),
            &w.rng,
            NOW,
        ),
        Err(ApprovalError::TooManyLive)
    );
}

/// Propose `plan(1)` again with this summary and case.
fn repropose(
    w: &mut World,
    summary: &str,
    c: &SafetyCase,
    now: i64,
) -> Result<Proposed, ApprovalError> {
    propose(
        &mut w.book,
        &agent(),
        MODEL,
        ChangeClass::PowerEquipment,
        &plan(1),
        summary,
        c,
        &w.rng,
        now,
    )
}

#[test]
fn a_changed_summary_or_case_never_gets_the_live_record_back() {
    const SUMMARY: &str = "Set Inverter A charge current from 40 A to 30 A";
    let mut w = world();
    let a = propose_plan(&mut w, &plan(1), NOW);
    let before = w.book.clone();
    let mut other = case();
    other.new_value = "20 A".into();
    let mut cited = case();
    cited.citations.push("FT-2".into());
    let changed: [(&str, SafetyCase); 3] = [
        ("Set Inverter A charge current from 40 A to 20 A", case()),
        (SUMMARY, other.clone()),
        (SUMMARY, cited),
    ];
    for (summary, c) in &changed {
        assert_eq!(
            repropose(&mut w, summary, c, NOW + 1),
            Err(ApprovalError::ProposalChanged),
            "{summary} / {c:?}"
        );
    }
    // refused calls change nothing
    assert_eq!(w.book, before);

    // once approved, the same holds: an approved record is never handed
    // out for a changed case, and stays approved for the case Flynn signed
    open(&mut w.book, &a, &w.me, &w.rng, NOW + 2).unwrap();
    let x = sign(&mut w, &a, NOW + 2);
    submit(&mut w, &a, &x, NOW + 2).unwrap();
    assert_eq!(state(&w, &a), ApprovalState::Approved);
    for (summary, c) in &changed {
        assert_eq!(
            repropose(&mut w, summary, c, NOW + 3),
            Err(ApprovalError::ProposalChanged),
            "approved: {summary} / {c:?}"
        );
    }
    assert_eq!(w.book.records.len(), 1);
    assert_eq!(w.book.get(&a).unwrap().case, case());
    assert_eq!(w.book.get(&a).unwrap().summary, SUMMARY);
    assert_eq!(state(&w, &a), ApprovalState::Approved);
    // the identical proposal still gets its record back
    let same = repropose(&mut w, SUMMARY, &case(), NOW + 3).unwrap();
    assert_eq!(same.id, a);
    assert!(same.existing);

    // after it closes, a changed case is a new record (with a new opening)
    deny(&mut w.book, &a, &w.me, NOW + 4).unwrap();
    let b = repropose(&mut w, SUMMARY, &other, NOW + 5).unwrap();
    assert!(!b.existing);
    assert_ne!(b.id, a);
    assert_eq!(w.book.get(&b.id).unwrap().state, ApprovalState::Pending);
    assert_eq!(w.book.get(&b.id).unwrap().case.new_value, "20 A");
}

// ------------------------------------------------------------- the challenge

#[test]
fn the_challenge_is_derived_from_plan_and_nonce() {
    let mut w = world();
    let id = opened(&mut w, &plan(1), NOW);
    let r = w.book.get(&id).unwrap().clone();
    let nonce = r.nonce.clone().unwrap();
    assert_eq!(nonce.len(), 64);
    let mut bytes = b"flynnos-approval-v1\0".to_vec();
    bytes.extend_from_slice(r.plan_hash.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(nonce.as_bytes());
    let want = disc_sha256::sha256(&bytes);
    assert_eq!(derive_challenge(&r.plan_hash, &nonce), want);
    let c = challenge(&w.book, &id, &w.me, NOW).unwrap();
    assert_eq!(b64::decode(&c.challenge_b64).unwrap(), want);
    assert_eq!(c.timeout_ms, OPENED_TTL_MS);
    assert_ne!(derive_challenge(&plan(2), &nonce), want);
    assert_ne!(derive_challenge(&r.plan_hash, &"0".repeat(64)), want);
    // not before it is opened
    let p = propose_plan(&mut w, &plan(2), NOW);
    assert_eq!(
        challenge(&w.book, &p, &w.me, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Pending))
    );
}

#[test]
fn plan_hash_is_sha256_hex_of_the_canonical_bytes() {
    assert_eq!(
        plan_hash(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

// ------------------------------------------------------------- approving

#[test]
fn no_approval_without_a_fresh_assertion() {
    let mut w = world();
    let id = propose_plan(&mut w, &plan(1), NOW);
    // nothing approves a record that was never opened
    let x = w.phone.assert(&rp(), &[7; 32]);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Pending))
    );
    open(&mut w.book, &id, &w.me, &w.rng, NOW).unwrap();
    // the session alone, or a consume, is not an approval
    assert_eq!(
        consume(&mut w.book, &id, &plan(1), NOW),
        Err(ApprovalError::WrongState(ApprovalState::Opened))
    );
    // a real assertion over another challenge (a sign-in) is refused
    let signin = w.portal.begin_signin(&w.rng, NOW, ADDR).unwrap();
    let x = w
        .phone
        .assert(&rp(), &b64::decode(&signin.challenge_b64).unwrap());
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::ChallengeMismatch))
    );
    // user verification is required (a bare tap is not Face ID)
    w.phone.uv = false;
    let x = sign(&mut w, &id, NOW);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::UserNotVerified))
    );
    w.phone.uv = true;
    assert_eq!(state(&w, &id), ApprovalState::Opened);
    // the real thing
    let x = sign(&mut w, &id, NOW + 1);
    let ok = submit(&mut w, &id, &x, NOW + 1).unwrap();
    assert_eq!(ok.expires_ms, NOW + 1 + APPROVED_TTL_MS);
    let r = w.book.get(&id).unwrap();
    assert_eq!(r.state, ApprovalState::Approved);
    assert_eq!(r.approved_ms, Some(NOW + 1));
    let ev = r.evidence.as_ref().unwrap();
    assert_eq!(ev.rp_id, "portal.example.test");
    assert_eq!(ev.origin, "https://portal.example.test");
    assert_eq!(ev.counter, ok.new_counter);
    assert_eq!(b64::decode(&ev.signature).unwrap(), x.signature);
    assert_eq!(
        b64::decode(&ev.authenticator_data).unwrap(),
        x.authenticator_data
    );
    assert_eq!(
        b64::decode(&ev.client_data_json).unwrap(),
        x.client_data_json
    );
    assert_eq!(b64::decode(&ev.credential_id).unwrap(), x.credential_id);
    // the passkey's counter moved on in the portal store
    assert_eq!(w.st.passkeys[0].counter, ok.new_counter);
}

#[test]
fn the_wrong_origin_or_rp_id_fails() {
    let mut w = world();
    let id = opened(&mut w, &plan(1), NOW);
    w.phone.origin_override = Some("https://evil.example.test".into());
    let x = sign(&mut w, &id, NOW);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::WrongOrigin))
    );
    w.phone.origin_override = None;
    w.phone.rp_id_override = Some("evil.example.test".into());
    let x = sign(&mut w, &id, NOW);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::RpIdHash))
    );
    w.phone.rp_id_override = None;
    w.phone.cross_origin = true;
    let x = sign(&mut w, &id, NOW);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::CrossOrigin))
    );
    assert_eq!(w.book.get(&id).unwrap().failures, 3);
}

#[test]
fn a_replayed_assertion_fails() {
    let mut w = world();
    let a = opened(&mut w, &plan(1), NOW);
    let x = sign(&mut w, &a, NOW);
    submit(&mut w, &a, &x, NOW).unwrap();
    // the same answer again on the same record: it is no longer opened
    assert_eq!(
        submit(&mut w, &a, &x, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Approved))
    );
    consume(&mut w.book, &a, &plan(1), NOW).unwrap();
    // a new record for the same plan has a new nonce: the old answer fails
    let b = opened(&mut w, &plan(1), NOW);
    assert_ne!(a, b);
    assert_eq!(
        submit(&mut w, &b, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::ChallengeMismatch))
    );
    // a fresh signature whose counter went backwards (a cloned key) fails
    let stored = w.st.passkeys[0].counter;
    w.phone.counter = stored - 1;
    let y = sign(&mut w, &b, NOW);
    assert_eq!(
        submit(&mut w, &b, &y, NOW),
        Err(ApprovalError::Webauthn(WaError::CounterRegressed))
    );
    assert_eq!(state(&w, &b), ApprovalState::Opened);
}

#[test]
fn a_failure_changes_only_the_count_and_the_cap_denies() {
    let mut w = world();
    let id = opened(&mut w, &plan(1), NOW);
    let before = w.book.get(&id).unwrap().clone();
    w.phone.uv = false;
    let x = sign(&mut w, &id, NOW);
    assert!(submit(&mut w, &id, &x, NOW).is_err());
    let mut after = w.book.get(&id).unwrap().clone();
    assert_eq!(after.failures, 1);
    after.failures = 0;
    assert_eq!(after, before, "nothing but the count changed");
    for _ in 1..MAX_APPROVE_TRIES - 1 {
        let x = sign(&mut w, &id, NOW);
        assert_eq!(
            submit(&mut w, &id, &x, NOW),
            Err(ApprovalError::Webauthn(WaError::UserNotVerified))
        );
    }
    let x = sign(&mut w, &id, NOW);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::TooManyTries)
    );
    assert_eq!(state(&w, &id), ApprovalState::Denied);
    // and a good answer after that does nothing
    w.phone.uv = true;
    let c = derive_challenge(&before.plan_hash, before.nonce.as_deref().unwrap());
    let x = w.phone.assert(&rp(), &c);
    assert_eq!(
        submit(&mut w, &id, &x, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Denied))
    );
}

#[test]
fn approval_of_a_cannot_satisfy_b() {
    let mut w = world();
    let a = opened(&mut w, &plan(1), NOW);
    let b = opened(&mut w, &plan(2), NOW);
    let xa = sign(&mut w, &a, NOW);
    assert_eq!(
        submit(&mut w, &b, &xa, NOW),
        Err(ApprovalError::Webauthn(WaError::ChallengeMismatch))
    );
    submit(&mut w, &a, &xa, NOW).unwrap();
    // A's approval does not run B's plan, nor A's id with B's plan
    assert_eq!(
        consume(&mut w.book, &b, &plan(1), NOW),
        Err(ApprovalError::WrongState(ApprovalState::Opened))
    );
    assert_eq!(
        consume(&mut w.book, &a, &plan(2), NOW),
        Err(ApprovalError::PlanMismatch)
    );
    // two records for the same plan from different agents: still separate
    let other = Principal::Agent(AgentPrincipal::new("remote-claude").unwrap());
    let c = propose(
        &mut w.book,
        &other,
        MODEL,
        ChangeClass::PowerEquipment,
        &plan(2),
        "Set Inverter A charge current",
        &case(),
        &w.rng,
        NOW,
    )
    .unwrap();
    assert!(!c.existing);
    assert_ne!(c.id, b);
    assert_eq!(
        consume(&mut w.book, &c.id, &plan(2), NOW),
        Err(ApprovalError::WrongState(ApprovalState::Pending))
    );
    assert_eq!(state(&w, &b), ApprovalState::Opened);
}

#[test]
fn a_wrong_plan_hash_fails() {
    let mut w = world();
    let id = approved(&mut w, &plan(1), NOW);
    assert_eq!(
        consume(&mut w.book, &id, &plan(2), NOW),
        Err(ApprovalError::PlanMismatch)
    );
    assert_eq!(
        consume(&mut w.book, &id, "not-a-hash", NOW),
        Err(ApprovalError::BadPlanHash)
    );
    assert_eq!(state(&w, &id), ApprovalState::Approved, "left as it was");
    let used = consume(&mut w.book, &id, &plan(1), NOW).unwrap();
    assert_eq!(used.plan_hash, plan(1));
    assert_eq!(used.proposed_by.agent, "code");
    assert_eq!(used.passkey_id, w.st.passkeys[0].id);
}

// ------------------------------------------------------------- time

#[test]
fn the_open_window_ends_at_exactly_two_minutes() {
    let mut w = world();
    let early = opened(&mut w, &plan(1), NOW);
    let late = opened(&mut w, &plan(2), NOW);
    assert_eq!(w.book.get(&late).unwrap().expires_ms, NOW + OPENED_TTL_MS);
    // one millisecond before: still good
    let x = sign(&mut w, &early, NOW + OPENED_TTL_MS - 1);
    submit(&mut w, &early, &x, NOW + OPENED_TTL_MS - 1).unwrap();
    // exactly two minutes after open: expired, for every step
    let t = NOW + OPENED_TTL_MS;
    assert_eq!(
        challenge(&w.book, &late, &w.me, t),
        Err(ApprovalError::Expired)
    );
    let c = {
        let r = w.book.get(&late).unwrap();
        derive_challenge(&r.plan_hash, r.nonce.as_deref().unwrap())
    };
    let x = w.phone.assert(&rp(), &c);
    assert_eq!(submit(&mut w, &late, &x, t), Err(ApprovalError::Expired));
    assert_eq!(state(&w, &late), ApprovalState::Expired);
    assert_eq!(w.book.get(&late).unwrap().failures, 0, "not a failure");
    // and it never opens again
    assert_eq!(
        open(&mut w.book, &late, &w.me, &w.rng, t + 1),
        Err(ApprovalError::Expired)
    );
}

#[test]
fn opening_again_does_not_extend_the_window() {
    let mut w = world();
    let id = opened(&mut w, &plan(1), NOW);
    let nonce = w.book.get(&id).unwrap().nonce.clone();
    let v = open(&mut w.book, &id, &w.me, &w.rng, NOW + 60_000).unwrap();
    assert_eq!(v.expires_ms, NOW + OPENED_TTL_MS);
    assert_eq!(v.opened_ms, Some(NOW));
    assert_eq!(w.book.get(&id).unwrap().nonce, nonce, "same nonce");
    // used and denied records never re-open
    let x = sign(&mut w, &id, NOW);
    submit(&mut w, &id, &x, NOW).unwrap();
    assert_eq!(
        open(&mut w.book, &id, &w.me, &w.rng, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Approved))
    );
    consume(&mut w.book, &id, &plan(1), NOW).unwrap();
    assert_eq!(
        open(&mut w.book, &id, &w.me, &w.rng, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Used))
    );
    let d = propose_plan(&mut w, &plan(2), NOW);
    deny(&mut w.book, &d, &w.me, NOW).unwrap();
    assert_eq!(
        open(&mut w.book, &d, &w.me, &w.rng, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Denied))
    );
    assert_eq!(
        deny(&mut w.book, &d, &w.me, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Denied))
    );
}

#[test]
fn a_pending_record_lapses_after_the_long_cap() {
    let mut w = world();
    let id = propose_plan(&mut w, &plan(1), NOW);
    assert_eq!(w.book.get(&id).unwrap().expires_ms, NOW + PENDING_TTL_MS);
    open(&mut w.book, &id, &w.me, &w.rng, NOW + PENDING_TTL_MS - 1).unwrap();
    let late = propose_plan(&mut w, &plan(2), NOW);
    assert_eq!(
        open(&mut w.book, &late, &w.me, &w.rng, NOW + PENDING_TTL_MS),
        Err(ApprovalError::Expired)
    );
}

#[test]
fn an_approval_is_good_for_a_short_window_only() {
    let mut w = world();
    let a = approved(&mut w, &plan(1), NOW);
    let b = approved(&mut w, &plan(2), NOW);
    consume(&mut w.book, &a, &plan(1), NOW + APPROVED_TTL_MS - 1).unwrap();
    assert_eq!(
        consume(&mut w.book, &b, &plan(2), NOW + APPROVED_TTL_MS),
        Err(ApprovalError::Expired)
    );
    let r = w.book.get(&b).unwrap();
    assert_eq!(r.state, ApprovalState::Expired);
    assert!(r.evidence.is_some(), "the evidence stays");
}

// ------------------------------------------------------------- single use

#[test]
fn use_is_single() {
    let mut w = world();
    let id = approved(&mut w, &plan(1), NOW);
    consume(&mut w.book, &id, &plan(1), NOW).unwrap();
    assert_eq!(
        consume(&mut w.book, &id, &plan(1), NOW),
        Err(ApprovalError::WrongState(ApprovalState::Used))
    );
    assert_eq!(
        deny(&mut w.book, &id, &w.me, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Used))
    );
    assert_eq!(
        consume(
            &mut w.book,
            "0a0b0c0d.0e0f1011.12131415.16171819",
            &plan(1),
            NOW
        ),
        Err(ApprovalError::NotFound)
    );
}

#[test]
fn deny_stops_a_live_record() {
    let mut w = world();
    let id = approved(&mut w, &plan(1), NOW);
    deny(&mut w.book, &id, &w.me, NOW).unwrap();
    assert_eq!(
        consume(&mut w.book, &id, &plan(1), NOW),
        Err(ApprovalError::WrongState(ApprovalState::Denied))
    );
}

fn tmp() -> std::path::PathBuf {
    let mut b = [0u8; 8];
    crate::Rng::fill(&crate::OsRng, &mut b);
    let p = std::env::temp_dir().join(format!("flynnos-approval-test-{}", secret::hex(&b)));
    std::fs::create_dir_all(&p).unwrap();
    p.join("auth")
}

#[test]
fn concurrent_consume_has_one_winner() {
    let p = tmp();
    let mut w = world();
    let ids: Vec<String> = (1..=8).map(|n| approved(&mut w, &plan(n), NOW)).collect();
    let store = ApprovalStore::new(AuthDir::open(&p).unwrap());
    let book = w.book.clone();
    store.update(|b| *b = book).unwrap();
    for (n, id) in (1..=8).zip(&ids) {
        let barrier = std::sync::Barrier::new(2);
        let results: Vec<_> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..2)
                .map(|_| {
                    let (p, id, barrier) = (&p, id, &barrier);
                    s.spawn(move || {
                        // each thread its own handle: only the file lock
                        // keeps them apart
                        let own = ApprovalStore::new(AuthDir::open(p).unwrap());
                        barrier.wait();
                        own.consume(id, &plan(n), NOW).unwrap()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "{id}");
        assert!(results.contains(&Err(ApprovalError::WrongState(ApprovalState::Used))));
        assert_eq!(
            store.read().unwrap().get(id).unwrap().state,
            ApprovalState::Used
        );
    }
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
}

#[test]
fn a_damaged_store_fails_closed() {
    let p = tmp();
    let store = ApprovalStore::new(AuthDir::open(&p).unwrap());
    assert_eq!(store.read().unwrap(), ApprovalBook::default());
    store.update(|b| b.records.clear()).unwrap();
    assert_eq!(store.read().unwrap().generation, 0, "no change, no write");
    let mut w = world();
    let id = approved(&mut w, &plan(1), NOW);
    let book = w.book.clone();
    store.update(|b| *b = book).unwrap();
    let good = std::fs::read_to_string(p.join(store::FILE)).unwrap();
    assert_eq!(store.read().unwrap().generation, 1);
    let damaged = [
        good.replace("\"format\": 1", "\"format\": 2"),
        good[..good.len() / 2].to_string(),
        good.replace("\"failures\": 0", "\"failures\": 0, \"extra\": true"),
        String::new(),
    ];
    for bad in damaged {
        std::fs::write(p.join(store::FILE), &bad).unwrap();
        assert!(store.read().is_err());
        assert!(store.update(|_| ()).is_err());
        assert!(store.consume(&id, &plan(1), NOW).is_err());
        assert_eq!(
            std::fs::read_to_string(p.join(store::FILE)).unwrap(),
            bad,
            "a damaged file is never rewritten"
        );
    }
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
}

// ------------------------------------------------------------- the page

#[test]
fn nothing_for_a_page_is_token_shaped() {
    let mut w = world();
    let a = propose_plan(&mut w, &plan(1), NOW);
    let b = opened(&mut w, &plan(2), NOW);
    assert!(!token_shaped(&a), "a record id is not token-shaped: {a}");
    let rows = list_pending(&w.book, &w.me, NOW);
    assert_eq!(rows.len(), 2);
    let v = serde_json::to_value(&rows).unwrap();
    assert!(scan_json(&v).is_empty(), "{:?}", scan_json(&v));
    // the list carries the one-line summary, never the case
    let text = v.to_string();
    assert!(!text.contains("Slower charging"));
    assert!(!text.contains(&plan(1)));
    let view = open(&mut w.book, &b, &w.me, &w.rng, NOW).unwrap();
    let v = serde_json::to_value(&view).unwrap();
    assert!(scan_json(&v).is_empty(), "{:?}", scan_json(&v));
    let text = v.to_string();
    let r = w.book.get(&b).unwrap();
    assert!(!text.contains(r.nonce.as_deref().unwrap()));
    assert!(!text.contains(&r.plan_hash));
    assert_eq!(view.plan_short, r.plan_hash[..12]);
    // an approved, used, denied or expired record leaves the pending list
    let x = sign(&mut w, &b, NOW);
    submit(&mut w, &b, &x, NOW).unwrap();
    assert_eq!(list_pending(&w.book, &w.me, NOW).len(), 1);
    assert!(list_pending(&w.book, &w.me, NOW + PENDING_TTL_MS).is_empty());
}

// ------------------------------------------------------------- evidence

fn tamper(field: &mut String, at: usize, f: impl FnOnce(&mut Vec<u8>, usize)) {
    let mut raw = b64::decode(field).unwrap();
    f(&mut raw, at);
    *field = b64::encode(&raw);
}

#[test]
fn recheck_passes_on_good_evidence_and_fails_on_any_tampered_byte() {
    let mut w = world();
    let id = approved(&mut w, &plan(1), NOW);
    let key = w.phone.public_key();
    let good = w.book.get(&id).unwrap().clone();
    recheck(&good, &key).unwrap();
    // it survives the store's JSON round trip
    let back = ApprovalBook::from_json(std::str::from_utf8(&w.book.to_json()).unwrap()).unwrap();
    recheck(back.get(&id).unwrap(), &key).unwrap();

    let flip = |raw: &mut Vec<u8>, at: usize| raw[at] ^= 0x01;

    // authenticatorData: any byte (RP ID hash, flags, counter)
    let ad_len = b64::decode(&good.evidence.as_ref().unwrap().authenticator_data)
        .unwrap()
        .len();
    for at in 0..ad_len {
        let mut r = good.clone();
        tamper(
            &mut r.evidence.as_mut().unwrap().authenticator_data,
            at,
            flip,
        );
        assert!(recheck(&r, &key).is_err(), "authenticatorData byte {at}");
    }
    // a flags change that passes every structural rule: only the signature
    // catches it
    let mut r = good.clone();
    tamper(
        &mut r.evidence.as_mut().unwrap().authenticator_data,
        32,
        |raw, at| raw[at] |= 0x08,
    );
    assert_eq!(
        recheck(&r, &key),
        Err(ApprovalError::Webauthn(WaError::BadSignature))
    );

    // clientDataJSON: any byte
    let cd_len = b64::decode(&good.evidence.as_ref().unwrap().client_data_json)
        .unwrap()
        .len();
    for at in 0..cd_len {
        let mut r = good.clone();
        tamper(&mut r.evidence.as_mut().unwrap().client_data_json, at, flip);
        assert!(recheck(&r, &key).is_err(), "clientDataJSON byte {at}");
    }
    // still valid JSON with the same meaning: only the signature catches it
    let mut r = good.clone();
    let ev = r.evidence.as_mut().unwrap();
    let text = String::from_utf8(b64::decode(&ev.client_data_json).unwrap()).unwrap();
    assert!(text.contains("\"crossOrigin\":false"));
    ev.client_data_json = b64::encode(
        text.replace("\"crossOrigin\":false", "\"crossOrigin\":null ")
            .as_bytes(),
    );
    assert_eq!(
        recheck(&r, &key),
        Err(ApprovalError::Webauthn(WaError::BadSignature))
    );

    // signature: any byte
    let sig_len = b64::decode(&good.evidence.as_ref().unwrap().signature)
        .unwrap()
        .len();
    for at in 0..sig_len {
        let mut r = good.clone();
        tamper(&mut r.evidence.as_mut().unwrap().signature, at, flip);
        assert_eq!(
            recheck(&r, &key),
            Err(ApprovalError::Webauthn(WaError::BadSignature)),
            "signature byte {at}"
        );
    }

    // the record's own binding: another plan hash or nonce fails
    let mut r = good.clone();
    r.plan_hash = plan(2);
    assert_eq!(
        recheck(&r, &key),
        Err(ApprovalError::Webauthn(WaError::ChallengeMismatch))
    );
    let mut r = good.clone();
    r.nonce = Some("0".repeat(64));
    assert!(recheck(&r, &key).is_err());
    // another key fails; no evidence is an error, not a pass
    let other = Authenticator::ed25519(2, b"other-credential-02").public_key();
    assert_eq!(
        recheck(&good, &other),
        Err(ApprovalError::Webauthn(WaError::BadSignature))
    );
    let mut r = good.clone();
    r.evidence = None;
    assert_eq!(recheck(&r, &key), Err(ApprovalError::NoEvidence));
}

#[test]
fn recheck_works_for_an_es256_passkey() {
    let mut w = world();
    // swap the enrolled passkey for a P-256 one (same id)
    let mut laptop = Authenticator::es256(b"approval-test-credential-02");
    let pk = &mut w.st.passkeys[0];
    pk.credential_id = b64::encode(&laptop.credential_id);
    pk.alg = "es256".into();
    pk.key = b64::encode(laptop.public_key().key_bytes());
    pk.counter = 0;
    let id = opened(&mut w, &plan(1), NOW);
    let c = challenge(&w.book, &id, &w.me, NOW).unwrap();
    let x = laptop.assert(&rp(), &b64::decode(&c.challenge_b64).unwrap());
    submit(&mut w, &id, &x, NOW).unwrap();
    recheck(w.book.get(&id).unwrap(), &laptop.public_key()).unwrap();
}

#[test]
fn recheck_uses_the_stored_key_after_the_passkey_is_gone() {
    let mut w = world();
    let id = approved(&mut w, &plan(1), NOW);
    let key = w.phone.public_key();
    let r = w.book.get(&id).unwrap().clone();
    let ev = r.evidence.as_ref().unwrap();
    // the key and algorithm as the passkey store held them when he signed
    assert_eq!(ev.alg, w.st.passkeys[0].alg);
    assert_eq!(ev.public_key, w.st.passkeys[0].key);
    assert_eq!(ev.public_key, b64::encode(key.key_bytes()));
    recheck_stored(&r).unwrap();

    // the passkey is revoked, then a recovery enrols a different one: the
    // portal store no longer knows the approving key
    let mut recovered = w.st.passkeys[0].clone();
    let fresh = Authenticator::es256(b"approval-test-credential-03");
    recovered.id = "f0f1f2f3f4f5".into();
    recovered.credential_id = b64::encode(&fresh.credential_id);
    recovered.alg = "es256".into();
    recovered.key = b64::encode(fresh.public_key().key_bytes());
    w.st.passkeys = vec![recovered];
    assert!(
        w.st.passkeys
            .iter()
            .all(|p| p.credential_id != ev.credential_id && p.key != ev.public_key)
    );
    // the record still re-checks, from the stored evidence alone and after
    // the store's JSON round trip
    let back = ApprovalBook::from_json(std::str::from_utf8(&w.book.to_json()).unwrap()).unwrap();
    recheck_stored(back.get(&id).unwrap()).unwrap();
    recheck(back.get(&id).unwrap(), &key).unwrap();

    // a swapped stored key fails; so does a bad algorithm or key text
    let mut bad = r.clone();
    bad.evidence.as_mut().unwrap().public_key = b64::encode(
        Authenticator::ed25519(2, b"other-credential-02")
            .public_key()
            .key_bytes(),
    );
    assert_eq!(
        recheck_stored(&bad),
        Err(ApprovalError::Webauthn(WaError::BadSignature))
    );
    let mut bad = r.clone();
    bad.evidence.as_mut().unwrap().alg = "rs256".into();
    assert_eq!(
        recheck_stored(&bad),
        Err(ApprovalError::Webauthn(WaError::UnsupportedAlgorithm))
    );
    let mut bad = r.clone();
    bad.evidence.as_mut().unwrap().alg = "es256".into();
    assert_eq!(
        recheck_stored(&bad),
        Err(ApprovalError::Webauthn(WaError::BadKey))
    );
    let mut bad = r.clone();
    bad.evidence.as_mut().unwrap().public_key = "not base64url!".into();
    assert_eq!(
        recheck_stored(&bad),
        Err(ApprovalError::Webauthn(WaError::BadKey))
    );
    let mut bad = r.clone();
    bad.evidence = None;
    assert_eq!(recheck_stored(&bad), Err(ApprovalError::NoEvidence));
}

#[test]
fn recheck_stored_works_for_an_es256_passkey() {
    let mut w = world();
    let mut laptop = Authenticator::es256(b"approval-test-credential-02");
    let pk = &mut w.st.passkeys[0];
    pk.credential_id = b64::encode(&laptop.credential_id);
    pk.alg = "es256".into();
    pk.key = b64::encode(laptop.public_key().key_bytes());
    pk.counter = 0;
    let id = opened(&mut w, &plan(1), NOW);
    let c = challenge(&w.book, &id, &w.me, NOW).unwrap();
    let x = laptop.assert(&rp(), &b64::decode(&c.challenge_b64).unwrap());
    submit(&mut w, &id, &x, NOW).unwrap();
    w.st.passkeys.clear();
    let r = w.book.get(&id).unwrap();
    assert_eq!(r.evidence.as_ref().unwrap().alg, "es256");
    recheck_stored(r).unwrap();
}
