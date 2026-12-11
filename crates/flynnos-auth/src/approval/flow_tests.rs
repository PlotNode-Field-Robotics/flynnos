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

/// Flynn's enrolled phone, his signed-in session (bound as the approval
/// device), and an empty book.
struct World {
    portal: Portal,
    st: PortalState,
    rng: CounterRng,
    phone: Authenticator,
    me: PortalPrincipal,
    book: ApprovalBook,
    dev: DeviceBook,
    limits: SessionLimits,
}

/// The world's approval device check (field borrows, so `&mut w.book` can
/// sit beside it).
macro_rules! dev {
    ($w:expr) => {
        DeviceCheck {
            binding: &$w.dev,
            portal: &$w.st,
            limits: $w.limits,
        }
    };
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
    let limits = SessionLimits::of(portal.config());
    let mut dev = DeviceBook::default();
    device::bind(
        &OwnerPath::from_local_owner_cli(),
        &mut dev,
        &st,
        limits,
        me.session_id(),
        NOW,
    )
    .unwrap();
    World {
        portal,
        st,
        rng,
        phone,
        me,
        book: ApprovalBook::default(),
        dev,
        limits,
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

/// A synthetic plan's canonical text, as TRON would hash it for its digest
/// (JCS: keys sorted, no whitespace): set Inverter A's charge current limit
/// from 40 to `n`.
fn plan_text(n: u32) -> String {
    format!(
        r#"{{"device_ops":[{{"action":"set","args":{{"from":40,"setting":"charge_current_limit","to":{n}}},"device":"inverter-a","op":"device","why":"battery runs warm"}}]}}"#
    )
}

/// That plan's hash, as TRON would make it for its digest.
fn plan(n: u32) -> String {
    plan_hash(plan_text(n).as_bytes())
}

/// The plan text whose hash is `hash` (one of `plan(0..1000)`).
fn plan_text_of(hash: &str) -> String {
    (0..1000)
        .map(plan_text)
        .find(|t| plan_hash(t.as_bytes()) == hash)
        .expect("a test plan hash")
}

fn propose_plan(w: &mut World, plan_hash: &str, now: i64) -> String {
    propose(
        &mut w.book,
        &agent(),
        MODEL,
        ChangeClass::PowerEquipment,
        plan_hash,
        plan_text_of(plan_hash).as_bytes(),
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
    open(&mut w.book, &id, &w.me, dev!(w), &w.rng, now).unwrap();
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
    let r = approve(&mut w.book, id, &w.me, dev!(w), &answer(x), &rp(), now);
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
            plan_text(1).as_bytes(),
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
            plan_text(1).as_bytes(),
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
                plan_text(1).as_bytes(),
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
        plan_text(1).as_bytes(),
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
            plan_text(1).as_bytes(),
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
            plan_text(1).as_bytes(),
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
                plan_text(1).as_bytes(),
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
        plan_text(1).as_bytes(),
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
            plan_text(999).as_bytes(),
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
        plan_text(1).as_bytes(),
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
    open(&mut w.book, &a, &w.me, dev!(w), &w.rng, NOW + 2).unwrap();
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
    open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW).unwrap();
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
        plan_text(2).as_bytes(),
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
        open(&mut w.book, &late, &w.me, dev!(w), &w.rng, t + 1),
        Err(ApprovalError::Expired)
    );
}

#[test]
fn opening_again_does_not_extend_the_window() {
    let mut w = world();
    let id = opened(&mut w, &plan(1), NOW);
    let nonce = w.book.get(&id).unwrap().nonce.clone();
    let v = open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW + 60_000).unwrap();
    assert_eq!(v.expires_ms, NOW + OPENED_TTL_MS);
    assert_eq!(v.opened_ms, Some(NOW));
    assert_eq!(w.book.get(&id).unwrap().nonce, nonce, "same nonce");
    // used and denied records never re-open
    let x = sign(&mut w, &id, NOW);
    submit(&mut w, &id, &x, NOW).unwrap();
    assert_eq!(
        open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Approved))
    );
    consume(&mut w.book, &id, &plan(1), NOW).unwrap();
    assert_eq!(
        open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Used))
    );
    let d = propose_plan(&mut w, &plan(2), NOW);
    deny(&mut w.book, &d, &w.me, NOW).unwrap();
    assert_eq!(
        open(&mut w.book, &d, &w.me, dev!(w), &w.rng, NOW),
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
    open(
        &mut w.book,
        &id,
        &w.me,
        dev!(w),
        &w.rng,
        NOW + PENDING_TTL_MS - 1,
    )
    .unwrap();
    let late = propose_plan(&mut w, &plan(2), NOW);
    assert_eq!(
        open(
            &mut w.book,
            &late,
            &w.me,
            dev!(w),
            &w.rng,
            NOW + PENDING_TTL_MS
        ),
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
    let view = open(&mut w.book, &b, &w.me, dev!(w), &w.rng, NOW).unwrap();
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

// ------------------------------------------------------------- the plan

/// Propose `plan_hash` with these plan bytes (the agent's usual summary and
/// case).
fn propose_bytes(w: &mut World, plan_hash: &str, bytes: &[u8]) -> Result<Proposed, ApprovalError> {
    propose(
        &mut w.book,
        &agent(),
        MODEL,
        ChangeClass::PowerEquipment,
        plan_hash,
        bytes,
        "Set Inverter A charge current from 40 A to 30 A",
        &case(),
        &w.rng,
        NOW,
    )
}

#[test]
fn plan_bytes_that_do_not_hash_to_the_plan_hash_are_refused() {
    let mut w = world();
    // another plan's bytes
    assert_eq!(
        propose_bytes(&mut w, &plan(1), plan_text(2).as_bytes()),
        Err(ApprovalError::PlanBytesMismatch)
    );
    // the same plan, not in canonical form (a space, other key order): these
    // bytes do not hash to the plan hash, so they are refused for that
    // (non-canonical bytes that do hash to their own hash are refused as
    // not canonical: see `non_canonical_plan_bytes_are_refused`)
    let spaced = plan_text(1).replacen(':', ": ", 1);
    assert_eq!(
        propose_bytes(&mut w, &plan(1), spaced.as_bytes()),
        Err(ApprovalError::PlanBytesMismatch)
    );
    let reordered = plan_text(1).replace(
        r#""from":40,"setting":"charge_current_limit""#,
        r#""setting":"charge_current_limit","from":40"#,
    );
    assert_ne!(reordered, plan_text(1));
    assert_eq!(
        propose_bytes(&mut w, &plan(1), reordered.as_bytes()),
        Err(ApprovalError::PlanBytesMismatch)
    );
    // no bytes at all
    assert_eq!(
        propose_bytes(&mut w, &plan(1), b""),
        Err(ApprovalError::PlanBytesMismatch)
    );
    assert!(w.book.records.is_empty(), "nothing was recorded");
    assert_eq!(
        ApprovalError::PlanBytesMismatch.code(),
        "plan_bytes_mismatch"
    );
    // the matching bytes are stored as given
    let id = propose_bytes(&mut w, &plan(1), plan_text(1).as_bytes())
        .unwrap()
        .id;
    let r = w.book.get(&id).unwrap();
    assert_eq!(r.plan, plan_text(1));
    assert_eq!(plan_hash(r.plan.as_bytes()), r.plan_hash);
}

/// A device plan of exactly `len` bytes (padding one argument).
fn padded_plan(len: usize) -> String {
    let head = r#"{"device_ops":[{"action":"set","args":{"note":""#;
    let tail = r#""},"device":"inverter-a","op":"device","why":"w"}]}"#;
    let t = format!("{head}{}{tail}", "x".repeat(len - head.len() - tail.len()));
    assert_eq!(t.len(), len);
    t
}

#[test]
fn an_oversized_plan_is_refused() {
    let mut w = world();
    let big = padded_plan(MAX_PLAN_BYTES + 1);
    assert_eq!(
        propose_bytes(&mut w, &plan_hash(big.as_bytes()), big.as_bytes()),
        Err(ApprovalError::PlanTooLarge)
    );
    let huge = padded_plan(1024 * 1024);
    assert_eq!(
        propose_bytes(&mut w, &plan_hash(huge.as_bytes()), huge.as_bytes()),
        Err(ApprovalError::PlanTooLarge)
    );
    assert!(w.book.records.is_empty());
    assert_eq!(ApprovalError::PlanTooLarge.code(), "plan_too_large");
    // exactly at the cap is fine
    let edge = padded_plan(MAX_PLAN_BYTES);
    let id = propose_bytes(&mut w, &plan_hash(edge.as_bytes()), edge.as_bytes())
        .unwrap()
        .id;
    assert_eq!(w.book.get(&id).unwrap().plan.len(), MAX_PLAN_BYTES);
}

#[test]
fn a_plan_the_page_cannot_show_in_full_is_refused() {
    let mut w = world();
    let token = format!("abc{}", "1a".repeat(20));
    assert!(token_shaped(&token));
    let bad = [
        "not json".to_string(),
        "[]".to_string(),
        r#"{"device_ops":[]}"#.to_string(),
        r#"{"device_ops":{}}"#.to_string(),
        r#"{"device_ops":[{"action":"set","device":"inverter-a","op":"device","why":"w"}],"x":1}"#
            .to_string(),
        r#"{"ops":[{"action":"set","device":"inverter-a","op":"device","why":"w"}]}"#.to_string(),
        // an op that is not a device op, or has an unknown key
        r#"{"device_ops":[{"action":"set","device":"inverter-a","op":"create","why":"w"}]}"#
            .to_string(),
        r#"{"device_ops":[{"action":"set","device":"inverter-a","extra":1,"op":"device","why":"w"}]}"#
            .to_string(),
        // a required text missing or empty, args not an object
        r#"{"device_ops":[{"action":"set","op":"device","why":"w"}]}"#.to_string(),
        r#"{"device_ops":[{"action":"","device":"inverter-a","op":"device","why":"w"}]}"#
            .to_string(),
        r#"{"device_ops":[{"action":"set","device":"inverter-a","op":"device"}]}"#.to_string(),
        r#"{"device_ops":[{"action":"set","args":[1],"device":"inverter-a","op":"device","why":"w"}]}"#
            .to_string(),
        // a setting that is not text
        r#"{"device_ops":[{"action":"set","args":{"setting":7},"device":"inverter-a","op":"device","why":"w"}]}"#
            .to_string(),
        // control characters or a pasted secret anywhere
        r#"{"device_ops":[{"action":"set","args":{"to":"a
b"},"device":"inverter-a","op":"device","why":"w"}]}"#
            .to_string(),
        format!(
            r#"{{"device_ops":[{{"action":"set","args":{{"to":"{token}"}},"device":"inverter-a","op":"device","why":"w"}}]}}"#
        ),
        format!(
            r#"{{"device_ops":[{{"action":"set","device":"inverter-a","op":"device","why":"{token}"}}]}}"#
        ),
    ];
    for b in &bad {
        assert_eq!(
            propose_bytes(&mut w, &plan_hash(b.as_bytes()), b.as_bytes()),
            Err(ApprovalError::BadPlan),
            "{b}"
        );
    }
    let not_utf8 = b"{\"device_ops\":[\xff]}";
    assert_eq!(
        propose_bytes(&mut w, &plan_hash(not_utf8), not_utf8),
        Err(ApprovalError::BadPlan)
    );
    assert!(w.book.records.is_empty());
    assert_eq!(ApprovalError::BadPlan.code(), "bad_plan");
}

#[test]
fn the_page_shows_the_plan_bytes_not_the_agents_words() {
    let mut w = world();
    // the agent's summary and case say 40 A -> 30 A; the plan sets 20
    let id = opened(&mut w, &plan(20), NOW);
    let r = w.book.get(&id).unwrap();
    assert_eq!(r.case.new_value, "30 A");
    let view = open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW).unwrap();
    assert_eq!(
        view.ops,
        vec![PlanOp {
            device: "inverter-a".into(),
            action: "set".into(),
            setting: Some("charge_current_limit".into()),
            from: Some(serde_json::json!(40)),
            to: Some(serde_json::json!(20)),
            args: serde_json::json!({"from": 40, "setting": "charge_current_limit", "to": 20}),
            why: "battery runs warm".into(),
        }]
    );
    // the agent's words are shown beside the ops, unchanged, never in their
    // place
    assert_eq!(
        view.summary,
        "Set Inverter A charge current from 40 A to 30 A"
    );
    assert_eq!(view.case, case());
    let v = serde_json::to_value(&view).unwrap();
    assert_eq!(v["ops"][0]["to"], 20);
    assert_eq!(v["ops"][0]["from"], 40);
    assert_eq!(v["ops"][0]["setting"], "charge_current_limit");
    assert_eq!(v["ops"][0]["device"], "inverter-a");
    assert!(scan_json(&v).is_empty(), "{:?}", scan_json(&v));

    // `key`/`value` ops (and ops without from or args) show what they have,
    // several ops in order
    let two = concat!(
        r#"{"device_ops":[{"action":"set","args":{"key":"mode","value":"eco"},"device":"charger-b","op":"device","why":"w"},"#,
        r#"{"action":"turn_off","device":"charger-b","op":"device","why":"w"}]}"#
    );
    let id = propose_bytes(&mut w, &plan_hash(two.as_bytes()), two.as_bytes())
        .unwrap()
        .id;
    let view = open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW).unwrap();
    assert_eq!(view.ops.len(), 2);
    assert_eq!(view.ops[0].setting.as_deref(), Some("mode"));
    assert_eq!(view.ops[0].from, None);
    assert_eq!(view.ops[0].to, Some(serde_json::json!("eco")));
    assert_eq!(view.ops[1].action, "turn_off");
    assert_eq!(view.ops[1].setting, None);
    assert_eq!(view.ops[1].to, None);
    assert_eq!(view.ops[1].args, serde_json::json!({}));
}

#[test]
fn the_plan_bytes_survive_the_round_trip() {
    let p = tmp();
    let store = ApprovalStore::new(AuthDir::open(&p).unwrap());
    let mut w = world();
    let id = propose_plan(&mut w, &plan(20), NOW);
    let book = w.book.clone();
    store.update(|b| *b = book).unwrap();
    let back = store.read().unwrap();
    assert_eq!(back.records, w.book.records);
    assert_eq!(back.get(&id).unwrap().plan, plan_text(20));
    // and the page reads the same ops from the loaded record
    let mut loaded = back.clone();
    let from_disk = open(&mut loaded, &id, &w.me, dev!(w), &w.rng, NOW).unwrap();
    let in_memory = open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW).unwrap();
    assert_eq!(from_disk.ops, in_memory.ops);
    assert_eq!(from_disk.ops[0].to, Some(serde_json::json!(20)));
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
}

#[test]
fn tampered_plan_bytes_fail_recheck_consume_and_open() {
    let mut w = world();
    let id = approved(&mut w, &plan(1), NOW);
    let key = w.phone.public_key();
    let good = w.book.get(&id).unwrap().clone();
    recheck(&good, &key).unwrap();
    recheck_stored(&good).unwrap();
    // another value, one changed byte, a trailing space, nothing at all
    let edits = [
        plan_text(2),
        plan_text(1).replace("inverter-a", "inverter-b"),
        format!("{} ", plan_text(1)),
        String::new(),
    ];
    for bytes in &edits {
        let mut r = good.clone();
        r.plan = bytes.clone();
        assert_eq!(
            recheck(&r, &key),
            Err(ApprovalError::PlanBytesMismatch),
            "{bytes}"
        );
        assert_eq!(
            recheck_stored(&r),
            Err(ApprovalError::PlanBytesMismatch),
            "{bytes}"
        );
        // and it survives the store's JSON round trip as tampered
        let mut book = w.book.clone();
        book.records[0].plan = bytes.clone();
        let back = ApprovalBook::from_json(std::str::from_utf8(&book.to_json()).unwrap()).unwrap();
        assert_eq!(
            recheck_stored(back.get(&id).unwrap()),
            Err(ApprovalError::PlanBytesMismatch)
        );
        // the executor is refused and the record is left as it was
        assert_eq!(
            consume(&mut book, &id, &plan(1), NOW),
            Err(ApprovalError::PlanBytesMismatch)
        );
        assert_eq!(book.get(&id).unwrap().state, ApprovalState::Approved);
    }
    // a pending record with tampered bytes never opens, and stays pending
    let p = propose_plan(&mut w, &plan(3), NOW);
    let i = w.book.records.iter().position(|r| r.id == p).unwrap();
    w.book.records[i].plan = plan_text(4);
    assert_eq!(
        open(&mut w.book, &p, &w.me, dev!(w), &w.rng, NOW),
        Err(ApprovalError::PlanBytesMismatch)
    );
    assert_eq!(state(&w, &p), ApprovalState::Pending);
    assert!(w.book.get(&p).unwrap().nonce.is_none());
    // the untouched record still checks and is used once
    assert_eq!(w.book.get(&id).unwrap(), &good);
    consume(&mut w.book, &id, &plan(1), NOW).unwrap();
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

    // the record's own binding: another plan hash or nonce fails (another
    // plan hash with its own matching bytes: the signature does not cover
    // it; another plan hash alone: the stored bytes no longer match)
    let mut r = good.clone();
    r.plan_hash = plan(2);
    r.plan = plan_text(2);
    assert_eq!(
        recheck(&r, &key),
        Err(ApprovalError::Webauthn(WaError::ChallengeMismatch))
    );
    let mut r = good.clone();
    r.plan_hash = plan(2);
    assert_eq!(recheck(&r, &key), Err(ApprovalError::PlanBytesMismatch));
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

// ------------------------------------------------- the re-check's SHOULDs

/// `text` as a plan proposal with its own hash.
fn propose_own(w: &mut World, text: &str) -> Result<Proposed, ApprovalError> {
    propose_bytes(w, &plan_hash(text.as_bytes()), text.as_bytes())
}

#[test]
fn hidden_characters_never_reach_the_page() {
    let mut w = world();
    let hidden = [
        '\u{202E}', // right-to-left override: "\u{202E}03" shows as "30"
        '\u{202D}',
        '\u{2066}',
        '\u{2069}',
        '\u{200B}', // zero-width space
        '\u{200D}',
        '\u{200E}',
        '\u{2028}', // line separator
        '\u{2029}',
        '\u{2060}',
        '\u{FEFF}',
        '\u{00AD}',
        '\u{061C}',
        // the ones the first list missed (stage 11 review): TAG characters,
        // deprecated format controls, interlinear annotation, number signs,
        // musical format controls, variation selectors, Hangul fillers, the
        // combining grapheme joiner, a Mongolian variation selector
        '\u{E0001}',
        '\u{E0020}',
        '\u{E0041}',
        '\u{E007F}',
        '\u{206A}',
        '\u{206F}',
        '\u{FFF9}',
        '\u{FFFB}',
        '\u{0600}',
        '\u{0605}',
        '\u{06DD}',
        '\u{070F}',
        '\u{08E2}',
        '\u{1D173}',
        '\u{1D17A}',
        '\u{FE00}',
        '\u{FE0F}',
        '\u{E0100}',
        '\u{E01EF}',
        '\u{115F}',
        '\u{1160}',
        '\u{3164}',
        '\u{FFA0}',
        '\u{034F}',
        '\u{180B}',
    ];
    for h in hidden {
        // in a plan value, key, device, action or why
        let plans = [
            format!(
                r#"{{"device_ops":[{{"action":"set","args":{{"setting":"limit","to":"{h}03"}},"device":"inverter-a","op":"device","why":"w"}}]}}"#
            ),
            format!(
                r#"{{"device_ops":[{{"action":"set","args":{{"li{h}mit":3}},"device":"inverter-a","op":"device","why":"w"}}]}}"#
            ),
            format!(
                r#"{{"device_ops":[{{"action":"set","device":"inverter{h}-a","op":"device","why":"w"}}]}}"#
            ),
            format!(
                r#"{{"device_ops":[{{"action":"s{h}et","device":"inverter-a","op":"device","why":"w"}}]}}"#
            ),
            format!(
                r#"{{"device_ops":[{{"action":"set","device":"inverter-a","op":"device","why":"w{h}"}}]}}"#
            ),
        ];
        for p in &plans {
            assert_eq!(
                propose_own(&mut w, p),
                Err(ApprovalError::BadPlan),
                "{:?}",
                p
            );
        }
        // in the summary, a short case field, a paragraph, a citation
        let try_case = |w: &mut World, summary: &str, c: SafetyCase| {
            propose(
                &mut w.book,
                &agent(),
                MODEL,
                ChangeClass::PowerEquipment,
                &plan(1),
                plan_text(1).as_bytes(),
                summary,
                &c,
                &w.rng,
                NOW,
            )
        };
        assert_eq!(
            try_case(&mut w, &format!("Set to {h}03 A"), case()),
            Err(ApprovalError::BadSummary)
        );
        let mut c = case();
        c.new_value = format!("3{h}0 A");
        assert_eq!(
            try_case(&mut w, "s", c),
            Err(ApprovalError::BadCase("new_value"))
        );
        let mut c = case();
        c.why = format!("line one\nline{h}two");
        assert_eq!(try_case(&mut w, "s", c), Err(ApprovalError::BadCase("why")));
        let mut c = case();
        c.citations = vec![format!("man{h}ual")];
        assert_eq!(
            try_case(&mut w, "s", c),
            Err(ApprovalError::BadCase("citations"))
        );
    }
    // a secret split by a zero-width space is refused too (as hidden)
    let mut c = case();
    c.rollback = format!("use fos_at_{}\u{200B}{}", "A".repeat(20), "A".repeat(23));
    assert!(
        propose(
            &mut w.book,
            &agent(),
            MODEL,
            ChangeClass::PowerEquipment,
            &plan(1),
            plan_text(1).as_bytes(),
            "s",
            &c,
            &w.rng,
            NOW,
        )
        .is_err()
    );
    assert!(w.book.records.is_empty(), "nothing was recorded");
    // a paragraph may still carry plain newlines, and ordinary non-ASCII
    // text is fine
    let mut c = case();
    c.why = "Line one.\nLíne twö, 30 °C.".into();
    assert!(
        propose(
            &mut w.book,
            &agent(),
            MODEL,
            ChangeClass::PowerEquipment,
            &plan(1),
            plan_text(1).as_bytes(),
            "s",
            &c,
            &w.rng,
            NOW,
        )
        .is_ok()
    );
}

#[test]
fn non_canonical_plan_bytes_are_refused() {
    let mut w = world();
    let not_canonical = [
        // a repeated key: the parser keeps the last, the page would show 30
        r#"{"device_ops":[{"action":"set","args":{"setting":"limit","to":20,"to":30},"device":"inverter-a","op":"device","why":"w"}]}"#.to_string(),
        // other key order, spaces, a trailing newline, an escaped letter
        plan_text(1).replace(
            r#""from":40,"setting":"charge_current_limit""#,
            r#""setting":"charge_current_limit","from":40"#,
        ),
        plan_text(1).replacen(':', ": ", 1),
        format!("{}\n", plan_text(1)),
        plan_text(1).replace("inverter-a", "inverter-\\u0061"),
    ];
    for t in &not_canonical {
        assert_ne!(t, &plan_text(1));
        assert_eq!(
            propose_own(&mut w, t),
            Err(ApprovalError::PlanNotCanonical),
            "{t}"
        );
    }
    assert!(w.book.records.is_empty());
    assert_eq!(ApprovalError::PlanNotCanonical.code(), "plan_not_canonical");
    // TRON's own canonical text of the same plan is accepted
    let v: serde_json::Value = serde_json::from_str(&plan_text(1)).unwrap();
    assert_eq!(flynnos_items::canon::canonical(&v), plan_text(1));
    assert!(propose_own(&mut w, &plan_text(1)).is_ok());
}

#[test]
fn two_names_for_one_value_are_refused() {
    let mut w = world();
    for t in [
        r#"{"device_ops":[{"action":"set","args":{"setting":"limit","to":20,"value":30},"device":"inverter-a","op":"device","why":"w"}]}"#,
        r#"{"device_ops":[{"action":"set","args":{"key":"mode","setting":"limit","to":20},"device":"inverter-a","op":"device","why":"w"}]}"#,
    ] {
        assert_eq!(propose_own(&mut w, t), Err(ApprovalError::BadPlan), "{t}");
    }
}

// ------------------------------------------------------- deny is signed

/// The phone signs record `id`'s challenge for `d`.
fn sign_for(w: &mut World, id: &str, d: Decision, now: i64) -> Assertion {
    let c = challenge_for(&w.book, id, &w.me, d, now).unwrap();
    assert_eq!(c.user_verification, "required");
    w.phone
        .assert(&rp(), &b64::decode(&c.challenge_b64).unwrap())
}

fn submit_deny(
    w: &mut World,
    id: &str,
    x: &Assertion,
    now: i64,
) -> Result<SignedDenial, ApprovalError> {
    let r = deny_signed(&mut w.book, id, &w.me, dev!(w), &answer(x), &rp(), now);
    if let Ok(ok) = &r {
        assert!(note_deny_use(&mut w.st, ok, now));
    }
    r
}

#[test]
fn approve_and_deny_sign_different_challenges() {
    let mut w = world();
    let id = opened(&mut w, &plan(1), NOW);
    let r = w.book.get(&id).unwrap().clone();
    let nonce = r.nonce.clone().unwrap();
    assert_ne!(
        derive_decision_challenge(Decision::Approve, &r.plan_hash, &nonce),
        derive_decision_challenge(Decision::Deny, &r.plan_hash, &nonce)
    );
    assert_eq!(
        derive_challenge(&r.plan_hash, &nonce),
        derive_decision_challenge(Decision::Approve, &r.plan_hash, &nonce)
    );
    // a "no" signature sent as "yes" is refused, and counted
    let no = sign_for(&mut w, &id, Decision::Deny, NOW);
    assert_eq!(
        submit(&mut w, &id, &no, NOW),
        Err(ApprovalError::Webauthn(WaError::ChallengeMismatch))
    );
    assert_eq!(state(&w, &id), ApprovalState::Opened);
    assert_eq!(w.book.get(&id).unwrap().failures, 1);
    // a "yes" signature sent as "no" is refused too
    let yes = sign_for(&mut w, &id, Decision::Approve, NOW);
    assert_eq!(
        submit_deny(&mut w, &id, &yes, NOW),
        Err(ApprovalError::Webauthn(WaError::ChallengeMismatch))
    );
    assert_eq!(state(&w, &id), ApprovalState::Opened);
    // the real "no" denies it, and the passkey's counter moves on
    let no = sign_for(&mut w, &id, Decision::Deny, NOW);
    let d = submit_deny(&mut w, &id, &no, NOW).unwrap();
    assert_eq!(d.id, id);
    assert_eq!(state(&w, &id), ApprovalState::Denied);
    assert!(w.book.get(&id).unwrap().evidence.is_none());
    assert_eq!(w.st.passkeys[0].counter, d.new_counter);
    // replayed, it is refused: the record is closed
    assert_eq!(
        submit_deny(&mut w, &id, &no, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Denied))
    );
    assert_eq!(
        consume(&mut w.book, &id, &plan(1), NOW),
        Err(ApprovalError::WrongState(ApprovalState::Denied))
    );
}

#[test]
fn a_signed_deny_needs_an_opened_record_in_its_window() {
    let mut w = world();
    // not opened yet: no nonce, no challenge
    let id = propose_plan(&mut w, &plan(2), NOW);
    assert_eq!(
        challenge_for(&w.book, &id, &w.me, Decision::Deny, NOW),
        Err(ApprovalError::WrongState(ApprovalState::Pending))
    );
    open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW).unwrap();
    let no = sign_for(&mut w, &id, Decision::Deny, NOW);
    // too late
    assert_eq!(
        submit_deny(&mut w, &id, &no, NOW + OPENED_TTL_MS),
        Err(ApprovalError::Expired)
    );
    assert_eq!(state(&w, &id), ApprovalState::Expired);
}

#[test]
fn a_signed_deny_with_a_wrong_key_is_refused() {
    let mut w = world();
    let id = opened(&mut w, &plan(3), NOW);
    let c = challenge_for(&w.book, &id, &w.me, Decision::Deny, NOW).unwrap();
    let mut other = Authenticator::ed25519(9, b"approval-test-credential-01");
    let x = other.assert(&rp(), &b64::decode(&c.challenge_b64).unwrap());
    assert_eq!(
        submit_deny(&mut w, &id, &x, NOW),
        Err(ApprovalError::Webauthn(WaError::BadSignature))
    );
    assert_eq!(state(&w, &id), ApprovalState::Opened);
}

// ------------------------------------------------------ the approval device

#[test]
fn only_the_bound_session_is_the_approval_device() {
    let w = world();
    let owner = OwnerPath::from_local_owner_cli();
    let mut d = DeviceBook::default();
    // nothing bound: nobody is
    assert_eq!(
        device::require(&d, &w.st, w.limits, &w.me, NOW),
        Err(ApprovalError::NotApprovalDevice)
    );
    device::bind(&owner, &mut d, &w.st, w.limits, w.me.session_id(), NOW).unwrap();
    assert_eq!(device::require(&d, &w.st, w.limits, &w.me, NOW), Ok(()));
    // another session (the Mac, signed in with the same synced passkey) is not
    let mut other = d.clone();
    other.device.as_mut().unwrap().session_id = "ffffffffffff".into();
    assert_eq!(
        device::require(&other, &w.st, w.limits, &w.me, NOW),
        Err(ApprovalError::NotApprovalDevice)
    );
    // the session ended: refused
    let mut ended = w.st.clone();
    ended.sessions.clear();
    assert_eq!(
        device::require(&d, &ended, w.limits, &w.me, NOW),
        Err(ApprovalError::NotApprovalDevice)
    );
    assert_eq!(
        ApprovalError::NotApprovalDevice.code(),
        "not_approval_device"
    );
}

// --------------------------------------- hidden characters, from the tables

#[test]
fn every_code_point_in_the_hidden_tables_is_refused() {
    use super::service::HIDDEN_TABLES;
    let in_any = |c: u32| {
        HIDDEN_TABLES
            .iter()
            .any(|(_, t)| t.iter().any(|&(lo, hi)| lo <= c && c <= hi))
    };
    let mut walked = 0usize;
    for (name, table) in HIDDEN_TABLES {
        assert!(!table.is_empty(), "{name}");
        // sorted, non-overlapping, each range the right way round: the
        // binary search depends on it
        for &(lo, hi) in *table {
            assert!(lo <= hi, "{name}: {lo:X}..{hi:X}");
        }
        for pair in table.windows(2) {
            assert!(pair[0].1 < pair[1].0, "{name}: {:X?}", pair);
        }
        for &(lo, hi) in *table {
            // every code point in the range, one by one
            for cp in lo..=hi {
                let c = char::from_u32(cp).expect("no surrogates in the tables");
                assert!(super::service::hidden(c), "{name}: U+{cp:04X}");
                walked += 1;
            }
            // just outside the range: hidden only if another range or Cc
            // covers it (the tables are not wider than they say)
            for cp in [lo.wrapping_sub(1), hi + 1] {
                if let Some(c) = char::from_u32(cp) {
                    assert_eq!(
                        super::service::hidden(c),
                        c.is_control() || in_any(cp),
                        "{name}: U+{cp:04X} next to {lo:04X}..{hi:04X}"
                    );
                }
            }
        }
    }
    assert!(
        walked > 4096 + 240,
        "the tag block and the variation selectors alone"
    );
    // and the ends of each range reach the page through the whole flow:
    // a plan value, an argument key, the op's reason, the summary, a case
    // field
    let mut w = world();
    for (_, table) in HIDDEN_TABLES {
        for &(lo, hi) in *table {
            for cp in [lo, hi] {
                let h = char::from_u32(cp).unwrap();
                for p in [
                    format!(
                        r#"{{"device_ops":[{{"action":"set","args":{{"setting":"limit","to":"3{h}0"}},"device":"inverter-a","op":"device","why":"w"}}]}}"#
                    ),
                    format!(
                        r#"{{"device_ops":[{{"action":"set","args":{{"to{h}":30}},"device":"inverter-a","op":"device","why":"w"}}]}}"#
                    ),
                    format!(
                        r#"{{"device_ops":[{{"action":"set","device":"inverter-a","op":"device","why":"w{h}w"}}]}}"#
                    ),
                ] {
                    assert_eq!(
                        propose_own(&mut w, &p),
                        Err(ApprovalError::BadPlan),
                        "U+{cp:04X}"
                    );
                }
                let mut c = case();
                c.hazards = format!("none{h}known");
                let r = propose(
                    &mut w.book,
                    &agent(),
                    MODEL,
                    ChangeClass::PowerEquipment,
                    &plan(1),
                    plan_text(1).as_bytes(),
                    &format!("Set to 3{h}0 A"),
                    &case(),
                    &w.rng,
                    NOW,
                );
                assert_eq!(r, Err(ApprovalError::BadSummary), "U+{cp:04X}");
                let r = propose(
                    &mut w.book,
                    &agent(),
                    MODEL,
                    ChangeClass::PowerEquipment,
                    &plan(1),
                    plan_text(1).as_bytes(),
                    "s",
                    &c,
                    &w.rng,
                    NOW,
                );
                assert_eq!(r, Err(ApprovalError::BadCase("hazards")), "U+{cp:04X}");
            }
        }
    }
    assert!(w.book.records.is_empty());
}

#[test]
fn ordinary_visible_text_is_not_hidden() {
    use super::service::hidden;
    for c in [
        'a',
        'Z',
        '0',
        ' ',
        '-',
        '_',
        '\u{00E9}',
        '\u{00B0}',
        '\u{03A9}',
        '\u{4E2D}',
        '\u{0627}',
        '\u{0606}',
        '\u{2065}',
        '\u{FE10}',
        '\u{1F50B}',
        '\u{00A0}',
        '\u{2030}',
        '\u{FFFC}',
    ] {
        // U+2065 is unassigned but default-ignorable: it must be refused
        if c == '\u{2065}' {
            assert!(hidden(c));
            continue;
        }
        assert!(!hidden(c), "U+{:04X}", u32::from(c));
    }
    // the control characters still are, but a paragraph keeps its newlines
    assert!(hidden('\n') && hidden('\u{0000}') && hidden('\u{009F}'));
}

// ------------------------------------------------------- plain argument keys

#[test]
fn argument_keys_must_be_plain_and_cannot_look_alike() {
    let mut w = world();
    let with_args = |args: &str| {
        format!(
            r#"{{"device_ops":[{{"action":"set","args":{args},"device":"inverter-a","op":"device","why":"w"}}]}}"#
        )
    };
    for args in [
        // two rows that both read "to"
        r#"{"setting":"limit","to":20,"to ":30}"#.to_string(),
        // "to" with a Cyrillic o
        "{\"setting\":\"limit\",\"t\u{043E}\":30,\"to\":20}".to_string(),
        // a leading space, upper case, a digit first, a hyphen, a dot, empty
        r#"{" to":30}"#.to_string(),
        r#"{"To":30}"#.to_string(),
        r#"{"1to":30}"#.to_string(),
        r#"{"charge-limit":30}"#.to_string(),
        r#"{"a.b":30}"#.to_string(),
        r#"{"":30}"#.to_string(),
        // too long
        format!(r#"{{"{}":30}}"#, "a".repeat(65)),
        // nested keys are held to the same rule
        r#"{"limits":{"To":30}}"#.to_string(),
        r#"{"limits":[{"t\u043e":30}]}"#.to_string(),
    ] {
        let p = with_args(&args);
        assert_eq!(propose_own(&mut w, &p), Err(ApprovalError::BadPlan), "{p}");
    }
    assert!(w.book.records.is_empty());
    // plain keys pass, up to 64 characters, nested too
    for args in [
        r#"{"from":40,"setting":"charge_current_limit","to":30}"#.to_string(),
        format!(r#"{{"{}":30}}"#, "a".repeat(64)),
        r#"{"limits":{"a1_b2":[{"x":1}]}}"#.to_string(),
    ] {
        let p = with_args(&args);
        assert!(propose_own(&mut w, &p).is_ok(), "{p}");
    }
}

// ------------------------------------- the device check inside the library

#[test]
fn open_approve_and_deny_check_the_device_themselves() {
    let mut w = world();
    let id = propose_plan(&mut w, &plan(1), NOW);
    // nothing bound: open refuses and changes nothing
    let none = DeviceBook::default();
    let nobody = DeviceCheck {
        binding: &none,
        portal: &w.st,
        limits: w.limits,
    };
    let before = w.book.clone();
    assert_eq!(
        open(&mut w.book, &id, &w.me, nobody, &w.rng, NOW),
        Err(ApprovalError::NotApprovalDevice)
    );
    assert_eq!(w.book, before, "not opened, no nonce");
    // another session bound (the Mac): the same
    let mut mac = w.dev.clone();
    mac.device.as_mut().unwrap().session_id = "ffffffffffff".into();
    let elsewhere = DeviceCheck {
        binding: &mac,
        portal: &w.st,
        limits: w.limits,
    };
    assert_eq!(
        open(&mut w.book, &id, &w.me, elsewhere, &w.rng, NOW),
        Err(ApprovalError::NotApprovalDevice)
    );
    assert_eq!(w.book, before);

    // the device opens; a good answer sent with the wrong device check is
    // refused before the signature check: no failure is counted
    open(&mut w.book, &id, &w.me, dev!(w), &w.rng, NOW).unwrap();
    let opened_book = w.book.clone();
    let yes = sign(&mut w, &id, NOW);
    let no = sign_for(&mut w, &id, Decision::Deny, NOW);
    for binding in [&none, &mac] {
        let check = DeviceCheck {
            binding,
            portal: &w.st,
            limits: w.limits,
        };
        assert_eq!(
            approve(&mut w.book, &id, &w.me, check, &answer(&yes), &rp(), NOW),
            Err(ApprovalError::NotApprovalDevice)
        );
        assert_eq!(
            deny_signed(&mut w.book, &id, &w.me, check, &answer(&no), &rp(), NOW),
            Err(ApprovalError::NotApprovalDevice)
        );
    }
    assert_eq!(w.book, opened_book, "still opened, no failure counted");
    // an idle session (still stored) is not the device either
    let idle = DeviceCheck {
        binding: &w.dev,
        portal: &w.st,
        limits: SessionLimits {
            idle_ms: 0,
            absolute_ms: None,
        },
    };
    assert_eq!(
        approve(&mut w.book, &id, &w.me, idle, &answer(&yes), &rp(), NOW + 1),
        Err(ApprovalError::NotApprovalDevice)
    );
    assert_eq!(w.book, opened_book);
    // with the right check the same answer goes through
    submit(&mut w, &id, &yes, NOW).unwrap();
}

#[test]
fn another_enrolled_passkey_cannot_sign_for_the_device() {
    let mut w = world();
    // a second passkey on the account, not synced to the phone: say a
    // security key enrolled later. The device signed in with the first.
    let mut key = Authenticator::ed25519(7, b"approval-test-credential-07");
    let mut other = w.st.passkeys[0].clone();
    other.id = "e0e1e2e3e4e5".into();
    other.credential_id = b64::encode(&key.credential_id);
    other.key = b64::encode(key.public_key().key_bytes());
    other.counter = 0;
    w.st.passkeys.push(other);
    let id = opened(&mut w, &plan(1), NOW);
    for d in [Decision::Approve, Decision::Deny] {
        let c = challenge_for(&w.book, &id, &w.me, d, NOW).unwrap();
        let x = key.assert(&rp(), &b64::decode(&c.challenge_b64).unwrap());
        let r = match d {
            Decision::Approve => submit(&mut w, &id, &x, NOW).map(|_| ()),
            Decision::Deny => submit_deny(&mut w, &id, &x, NOW).map(|_| ()),
        };
        assert_eq!(r, Err(ApprovalError::UnknownCredential), "{d:?}");
    }
    let r = w.book.get(&id).unwrap();
    assert_eq!(r.state, ApprovalState::Opened);
    assert_eq!(r.failures, 2, "each try counts");
    // the device's own passkey still approves
    let x = sign(&mut w, &id, NOW);
    submit(&mut w, &id, &x, NOW).unwrap();
}

#[test]
fn the_store_checks_the_device_in_the_same_lock_as_the_decision() {
    let p = tmp();
    let dir = AuthDir::open(&p).unwrap();
    let mut w = world();
    let id = propose_plan(&mut w, &plan(1), NOW);
    let store = ApprovalStore::new(dir.clone());
    let devices = DeviceStore::new(dir.clone());
    let (book, binding, st) = (w.book.clone(), w.dev.clone(), w.st.clone());
    store.update(|b| *b = book).unwrap();
    devices.update(|b| *b = binding).unwrap();
    crate::portal_session::PortalStore::new(dir.clone())
        .update(|s| *s = st)
        .unwrap();
    let open_it = |store: &ApprovalStore| {
        store
            .update_on_device(w.limits, |b, d| {
                open(b, &id, &w.me, d, &w.rng, NOW).map(|v| v.state)
            })
            .unwrap()
    };
    // the binding cleared on disk: refused, nothing written
    devices
        .update(|b| device::clear(&OwnerPath::from_local_owner_cli(), b))
        .unwrap();
    let gen0 = store.read().unwrap().generation;
    assert_eq!(open_it(&store), Err(ApprovalError::NotApprovalDevice));
    assert_eq!(store.read().unwrap().generation, gen0);
    // bound again: it opens, and the change is saved
    let binding = w.dev.clone();
    devices.update(|b| *b = binding).unwrap();
    assert_eq!(open_it(&store), Ok("opened"));
    assert_eq!(
        store.read().unwrap().get(&id).unwrap().state,
        ApprovalState::Opened
    );
    // the session signed out on disk: refused
    crate::portal_session::PortalStore::new(dir.clone())
        .update(|s| s.sessions.clear())
        .unwrap();
    assert_eq!(open_it(&store), Err(ApprovalError::NotApprovalDevice));
    // a damaged binding file fails closed (an error, not "no device")
    std::fs::write(p.join(device::FILE), "{\"format\": 1,").unwrap();
    assert!(store.update_on_device(w.limits, |_, _| ()).is_err());
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
}
