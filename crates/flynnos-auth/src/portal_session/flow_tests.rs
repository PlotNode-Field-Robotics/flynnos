//! The sign-in flows end to end, with the software authenticator
//! (synthetic keys, no real device data).

use super::security::*;
use super::*;
use crate::CounterRng;
use flynnos_webauthn::synth::{Authenticator, Fmt};
use flynnos_webauthn::{RelyingParty, VerifiedAssertion, b64};

/// The step-up flows (FT-466), with the helpers below.
mod step_up;

/// The extension authorize tap (F-064.5).
mod ext;

const NOW: i64 = 1_000_000;
const ADDR: &str = "192.0.2.10";

fn rp() -> RelyingParty {
    RelyingParty::new("portal.example.test", "https://portal.example.test").unwrap()
}

/// Roomy per-address limits: most tests make many calls from one address.
fn portal() -> Portal {
    let mut cfg = PortalConfig::new(rp());
    cfg.per_addr_burst = 1000;
    Portal::new(cfg, &CounterRng::default())
}

fn owner() -> OwnerPath {
    OwnerPath::from_local_owner_cli()
}

fn phone() -> Authenticator {
    Authenticator::ed25519(1, b"phone-credential-id-0001")
}

fn laptop() -> Authenticator {
    Authenticator::es256(b"laptop-credential-id-0002")
}

fn enrol(
    p: &mut Portal,
    st: &mut PortalState,
    rng: &CounterRng,
    link: &str,
    a: &Authenticator,
    now: i64,
) -> Result<SignedIn, PortalError> {
    let i = p.begin_enrol(st, link, rng, now, ADDR)?;
    let ch = b64::decode(&i.challenge_b64).unwrap();
    let r = a.register(&rp(), &ch, Fmt::None);
    p.finish_enrol(
        st,
        link,
        &RegistrationAnswer {
            challenge_id: &i.id,
            client_data_json: &r.client_data_json,
            attestation_object: &r.attestation_object,
        },
        "test device",
        rng,
        now,
        ADDR,
    )
}

fn signin(
    p: &mut Portal,
    st: &mut PortalState,
    rng: &CounterRng,
    a: &mut Authenticator,
    old: Option<&str>,
    now: i64,
) -> Result<SignedIn, PortalError> {
    let i = p.begin_signin(rng, now, ADDR)?;
    let ch = b64::decode(&i.challenge_b64).unwrap();
    let x = a.assert(&rp(), &ch);
    p.finish_signin(
        st,
        &AssertionAnswer {
            challenge_id: &i.id,
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        old,
        rng,
        now,
        ADDR,
    )
}

fn cookie_of(s: &SignedIn) -> String {
    format!("{COOKIE_NAME}={}", s.secret)
}

fn who(
    p: &Portal,
    st: &PortalState,
    s: &SignedIn,
    now: i64,
) -> Result<Authenticated, RouteRefusal> {
    let c = cookie_of(s);
    p.authenticate(
        st,
        &RequestCreds {
            cookie: Some(&c),
            authorization: None,
        },
        now,
    )
}

/// A fresh passkey check for this session (the proof for add/revoke).
fn reauth(
    p: &mut Portal,
    st: &mut PortalState,
    rng: &CounterRng,
    a: &mut Authenticator,
    me: &PortalPrincipal,
    now: i64,
) -> VerifiedAssertion {
    let i = p.begin_reauth(st, me, rng, now, ADDR).unwrap();
    let ch = b64::decode(&i.challenge_b64).unwrap();
    let x = a.assert(&rp(), &ch);
    p.finish_reauth(
        st,
        me,
        &AssertionAnswer {
            challenge_id: &i.id,
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        now,
        ADDR,
    )
    .unwrap()
}

/// A state with one enrolled passkey and its signed-in session.
fn enrolled() -> (Portal, PortalState, CounterRng, Authenticator, SignedIn) {
    let mut p = portal();
    let mut st = PortalState::default();
    let rng = CounterRng::default();
    let mut a = phone();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    let s = enrol(&mut p, &mut st, &rng, &link, &a, NOW).unwrap();
    a.counter = 0;
    (p, st, rng, a, s)
}

#[test]
fn first_passkey_by_link_then_sign_in() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    assert_eq!(st.passkeys.len(), 1);
    assert!(who(&p, &st, &s, NOW + 1).is_ok(), "enrolling signs in");

    // nothing secret is stored
    let json = String::from_utf8(st.to_json()).unwrap();
    assert!(!json.contains(&s.secret));
    assert!(st.enrol_links.is_empty(), "the link is used up");

    let s2 = signin(&mut p, &mut st, &rng, &mut a, Some(&s.secret), NOW + 10).unwrap();
    assert_ne!(s.secret, s2.secret, "a fresh secret every sign-in");
    assert_ne!(s.session_id, s2.session_id);
    assert_eq!(
        who(&p, &st, &s, NOW + 11),
        Err(RouteRefusal::BadCredential),
        "the presented old session was rotated away"
    );
    assert!(who(&p, &st, &s2, NOW + 11).is_ok());
    assert_eq!(st.passkeys[0].counter, 1);
    assert_eq!(st.passkeys[0].last_used, Some(NOW + 10));
    assert!(s2.set_cookie().contains("HttpOnly"));
    assert!(
        !format!("{s2:?}").contains(&s2.secret),
        "Debug hides the secret"
    );
}

#[test]
fn a_link_works_once_and_a_stranger_gets_nothing() {
    let mut p = portal();
    let mut st = PortalState::default();
    let rng = CounterRng::default();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    // a made-up link, a link-shaped guess, no link
    for bad in ["", "nonsense", &format!("{ENROL_LINK}{}", "A".repeat(43))] {
        assert_eq!(
            p.begin_enrol(&st, bad, &rng, NOW, ADDR).err(),
            Some(PortalError::BadLink)
        );
    }
    enrol(&mut p, &mut st, &rng, &link, &phone(), NOW).unwrap();
    assert_eq!(
        enrol(&mut p, &mut st, &rng, &link, &laptop(), NOW + 1).err(),
        Some(PortalError::BadLink)
    );
    assert_eq!(st.passkeys.len(), 1);
}

#[test]
fn first_link_only_while_no_passkey_exists() {
    let mut p = portal();
    let mut st = PortalState::default();
    let rng = CounterRng::default();
    let l1 = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    let l2 = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    enrol(&mut p, &mut st, &rng, &l1, &phone(), NOW).unwrap();
    // the other first-link died with the first enrol
    assert_eq!(
        enrol(&mut p, &mut st, &rng, &l2, &laptop(), NOW + 1).err(),
        Some(PortalError::BadLink)
    );
    assert_eq!(
        p.mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW + 2)
            .err(),
        Some(PortalError::AlreadyEnrolled)
    );
}

#[test]
fn links_expire_and_die_after_failed_tries() {
    let mut p = portal();
    let mut st = PortalState::default();
    let rng = CounterRng::default();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    let late = NOW + ENROL_LINK_TTL_MS + 1;
    assert_eq!(
        p.begin_enrol(&st, &link, &rng, late, ADDR).err(),
        Some(PortalError::BadLink)
    );

    // bad registrations (wrong origin) burn tries
    let mut bad = phone();
    bad.origin_override = Some("https://evil.example.test".into());
    for _ in 0..MAX_LINK_TRIES {
        let e = enrol(&mut p, &mut st, &rng, &link, &bad, NOW + 5).err();
        assert!(matches!(e, Some(PortalError::Webauthn(_))), "{e:?}");
        // keep the rate limiter out of this test
        p = portal();
    }
    assert!(st.enrol_links.is_empty(), "five failures kill the link");
    assert!(st.passkeys.is_empty());
    assert_eq!(
        enrol(&mut p, &mut st, &rng, &link, &phone(), NOW + 6).err(),
        Some(PortalError::BadLink)
    );
}

#[test]
fn a_later_passkey_needs_a_fresh_assertion_from_an_existing_one() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;

    // re-check with the existing passkey
    let ri = p.begin_reauth(&st, &me, &rng, NOW + 2, ADDR).unwrap();
    let ch = b64::decode(&ri.challenge_b64).unwrap();
    let x = a.assert(&rp(), &ch);
    let proof = p
        .finish_reauth(
            &mut st,
            &me,
            &AssertionAnswer {
                challenge_id: &ri.id,
                credential_id: &x.credential_id,
                authenticator_data: &x.authenticator_data,
                client_data_json: &x.client_data_json,
                signature: &x.signature,
            },
            NOW + 2,
            ADDR,
        )
        .unwrap();

    // then register the new one
    let new = laptop();
    let bi = p
        .begin_add_passkey(&st, &me, &proof, &rng, NOW + 3, ADDR)
        .unwrap();
    let ch = b64::decode(&bi.challenge_b64).unwrap();
    let r = new.register(&rp(), &ch, Fmt::SelfPacked);
    let id = p
        .finish_add_passkey(
            &mut st,
            &me,
            proof,
            &RegistrationAnswer {
                challenge_id: &bi.id,
                client_data_json: &r.client_data_json,
                attestation_object: &r.attestation_object,
            },
            "laptop",
            &rng,
            NOW + 4,
            ADDR,
        )
        .unwrap();
    assert_eq!(st.passkeys.len(), 2);
    assert_eq!(st.passkey(&id).unwrap().label, "laptop");
    assert_eq!(st.passkey(&id).unwrap().alg, "es256");
}

/// A re-check proof for one session, used with another session, or late.
#[test]
fn a_reauth_proof_is_bound_to_its_session_and_to_now() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let s2 = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 2).unwrap();
    let other = who(&p, &st, &s2, NOW + 3).unwrap().principal;

    let ri = p.begin_reauth(&st, &me, &rng, NOW + 4, ADDR).unwrap();
    let ch = b64::decode(&ri.challenge_b64).unwrap();
    let x = a.assert(&rp(), &ch);
    let proof = p
        .finish_reauth(
            &mut st,
            &me,
            &AssertionAnswer {
                challenge_id: &ri.id,
                credential_id: &x.credential_id,
                authenticator_data: &x.authenticator_data,
                client_data_json: &x.client_data_json,
                signature: &x.signature,
            },
            NOW + 4,
            ADDR,
        )
        .unwrap();
    assert_eq!(
        p.begin_add_passkey(&st, &other, &proof, &rng, NOW + 5, ADDR)
            .err(),
        Some(PortalError::NeedsExistingPasskey),
        "another session cannot use it"
    );
    assert_eq!(
        p.begin_add_passkey(&st, &me, &proof, &rng, NOW + 4 + REAUTH_FRESH_MS + 1, ADDR)
            .err(),
        Some(PortalError::NeedsExistingPasskey),
        "a stale proof is refused"
    );
    assert!(
        p.begin_add_passkey(&st, &me, &proof, &rng, NOW + 5, ADDR)
            .is_ok()
    );
}

#[test]
fn a_sign_in_challenge_cannot_pass_as_a_reauth() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    // a sign-in challenge answered at the reauth endpoint
    let i = p.begin_signin(&rng, NOW + 2, ADDR).unwrap();
    let ch = b64::decode(&i.challenge_b64).unwrap();
    let x = a.assert(&rp(), &ch);
    let r = p.finish_reauth(
        &mut st,
        &me,
        &AssertionAnswer {
            challenge_id: &i.id,
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        NOW + 3,
        ADDR,
    );
    assert_eq!(r.err().map(PortalError::code), Some("challenge_unknown"));
}

#[test]
fn recovery_enrols_a_passkey_and_signs_everyone_else_out() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let s_other = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 2).unwrap();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, false, NOW + 3)
        .unwrap();
    let new = laptop();
    let s_new = enrol(&mut p, &mut st, &rng, &link, &new, NOW + 4).unwrap();
    assert_eq!(st.passkeys.len(), 2);
    assert_eq!(who(&p, &st, &s, NOW + 5), Err(RouteRefusal::BadCredential));
    assert_eq!(
        who(&p, &st, &s_other, NOW + 5),
        Err(RouteRefusal::BadCredential)
    );
    assert!(who(&p, &st, &s_new, NOW + 5).is_ok());
    assert_eq!(st.sessions.len(), 1);
}

#[test]
fn the_same_credential_cannot_be_enrolled_twice() {
    let (mut p, mut st, rng, a, _) = enrolled();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, false, NOW + 3)
        .unwrap();
    assert_eq!(
        enrol(&mut p, &mut st, &rng, &link, &a, NOW + 4).err(),
        Some(PortalError::DuplicateCredential)
    );
}

#[test]
fn sessions_end_after_the_idle_limit_and_touch_slides_it() {
    let (p, mut st, _rng, _a, s) = enrolled();
    let idle = p.config().idle_ms;
    assert_eq!(idle, 30 * DAY_MS);
    assert!(!who(&p, &st, &s, NOW + 1000).unwrap().touch);
    assert!(who(&p, &st, &s, NOW + TOUCH_EVERY_MS).unwrap().touch);
    assert!(who(&p, &st, &s, NOW + idle).is_ok());
    assert_eq!(who(&p, &st, &s, NOW + idle + 1), Err(RouteRefusal::Expired));
    assert!(p.touch(&mut st, &s.session_id, NOW + idle));
    assert!(
        who(&p, &st, &s, NOW + idle + 1).is_ok(),
        "use slid the limit"
    );
    assert!(!p.touch(&mut st, "nope", NOW));
}

#[test]
fn sign_out_revoke_and_everywhere() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let s2 = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 2).unwrap();
    let s3 = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 3).unwrap();
    assert!(sign_out(&mut st, &s.secret));
    assert!(who(&p, &st, &s, NOW + 4).is_err());
    assert!(revoke_session(&mut st, &s2.session_id));
    assert!(!revoke_session(&mut st, &s2.session_id));
    assert!(who(&p, &st, &s3, NOW + 4).is_ok());
    assert_eq!(sign_out_everywhere(&mut st), 1);
    assert!(who(&p, &st, &s3, NOW + 5).is_err());
    assert_eq!(st.passkeys.len(), 1, "passkeys stay");
}

#[test]
fn revoking_a_passkey_needs_a_fresh_check_ends_its_sessions_but_never_the_last() {
    let (mut p, mut st, rng, _a, s) = enrolled();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, false, NOW + 3)
        .unwrap();
    let mut second = laptop();
    let s2 = enrol(&mut p, &mut st, &rng, &link, &second, NOW + 4).unwrap();
    // recovery cleared the first session; sign in on the first passkey again
    assert!(who(&p, &st, &s, NOW + 5).is_err());
    let first_id = st.passkeys[0].id.clone();
    let second_id = st.passkeys[1].id.clone();
    let mut a = phone();
    a.counter = st.passkeys[0].counter;
    let s1 = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 6).unwrap();
    let me = who(&p, &st, &s1, NOW + 7).unwrap().principal;

    // a stale proof is refused and nothing is removed
    let old = reauth(&mut p, &mut st, &rng, &mut a, &me, NOW + 8);
    assert_eq!(
        revoke_passkey(&mut st, &me, old, &second_id, NOW + 8 + REAUTH_FRESH_MS + 1),
        Err(PortalError::NeedsExistingPasskey)
    );
    assert_eq!(st.passkeys.len(), 2);

    let proof = reauth(&mut p, &mut st, &rng, &mut a, &me, NOW + 9);
    revoke_passkey(&mut st, &me, proof, &second_id, NOW + 9).unwrap();
    assert!(who(&p, &st, &s2, NOW + 10).is_err(), "its session ended");
    assert!(who(&p, &st, &s1, NOW + 10).is_ok());

    let proof = reauth(&mut p, &mut st, &rng, &mut a, &me, NOW + 11);
    assert_eq!(
        revoke_passkey(&mut st, &me, proof, &first_id, NOW + 11),
        Err(PortalError::LastPasskey)
    );
    let proof = reauth(&mut p, &mut st, &rng, &mut a, &me, NOW + 12);
    assert_eq!(
        revoke_passkey(&mut st, &me, proof, "nope", NOW + 12),
        Err(PortalError::NotFound)
    );
    // a revoked passkey cannot sign in
    let r = signin(&mut p, &mut st, &rng, &mut second, None, NOW + 13);
    assert_eq!(r.err(), Some(PortalError::UnknownCredential));
}

/// A proof made for one session cannot revoke from another session.
#[test]
fn a_revoke_proof_is_bound_to_its_session() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let s2 = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 2).unwrap();
    let other = who(&p, &st, &s2, NOW + 3).unwrap().principal;
    let proof = reauth(&mut p, &mut st, &rng, &mut a, &me, NOW + 4);
    let mut grants = crate::State::default();
    assert_eq!(
        revoke_token(&st, &mut grants, &other, proof, "x", NOW + 5),
        Err(PortalError::NeedsExistingPasskey)
    );
}

#[test]
fn recovery_removes_the_old_passkeys_unless_told_not_to() {
    // default (true): the old passkey stops working
    let (mut p, mut st, rng, mut a, _s) = enrolled();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, true, NOW + 3)
        .unwrap();
    let new = laptop();
    let s_new = enrol(&mut p, &mut st, &rng, &link, &new, NOW + 4).unwrap();
    assert_eq!(st.passkeys.len(), 1);
    assert_eq!(st.passkeys[0].id, s_new.passkey_id);
    let r = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 5);
    assert_eq!(r.err(), Some(PortalError::UnknownCredential));
    // a first-passkey link never removes anything, whatever the flag says
    let mut st2 = PortalState::default();
    let l = p
        .mint_enrol_link(&owner(), &mut st2, &rng, LinkKind::First, true, NOW)
        .unwrap();
    assert!(!st2.enrol_links[0].revoke_other_passkeys);
    enrol(&mut p, &mut st2, &rng, &l, &phone(), NOW + 6).unwrap();
}

#[test]
fn absolute_lifetime_is_off_by_default_and_enforced_when_set() {
    let (p, st, _rng, _a, s) = enrolled();
    assert!(p.config().absolute_ms.is_none());
    assert!(who(&p, &st, &s, NOW + 29 * DAY_MS).is_ok());

    let mut cfg = PortalConfig::new(rp());
    cfg.absolute_ms = Some(10 * DAY_MS);
    let mut p = Portal::new(cfg, &CounterRng::default());
    let mut st = PortalState::default();
    let rng = CounterRng::default();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    let s = enrol(&mut p, &mut st, &rng, &link, &phone(), NOW).unwrap();
    assert!(s.set_cookie().contains(&format!("Max-Age={}", 10 * 86_400)));
    // used every day, still ends at 10 days
    for d in 1..=10 {
        assert!(p.touch(&mut st, &s.session_id, NOW + d * DAY_MS));
        assert!(who(&p, &st, &s, NOW + d * DAY_MS).is_ok(), "day {d}");
    }
    assert_eq!(
        who(&p, &st, &s, NOW + 10 * DAY_MS + 1),
        Err(RouteRefusal::Expired)
    );
}

#[test]
fn counter_going_back_is_refused_and_zero_counters_are_fine() {
    let (mut p, mut st, rng, mut a, _) = enrolled();
    signin(&mut p, &mut st, &rng, &mut a, None, NOW + 1).unwrap();
    signin(&mut p, &mut st, &rng, &mut a, None, NOW + 2).unwrap();
    a.counter = 0; // a clone that starts over
    let r = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 3);
    assert_eq!(r.err().map(PortalError::code), Some("counter_regressed"));

    // a synced passkey that reports 0 forever
    let mut p = portal();
    let mut st = PortalState::default();
    let mut synced = phone();
    synced.counts = false;
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    enrol(&mut p, &mut st, &rng, &link, &synced, NOW).unwrap();
    for t in 1..4 {
        signin(&mut p, &mut st, &rng, &mut synced, None, NOW + t).unwrap();
    }
}

#[test]
fn unknown_credentials_and_wrong_keys_get_nothing() {
    let (mut p, mut st, rng, _a, _) = enrolled();
    let mut stranger = Authenticator::ed25519(9, b"stranger-credential-id-9");
    assert_eq!(
        signin(&mut p, &mut st, &rng, &mut stranger, None, NOW + 1).err(),
        Some(PortalError::UnknownCredential)
    );
    // right credential id, wrong key
    let mut forger = Authenticator::ed25519(8, b"phone-credential-id-0001");
    let r = signin(&mut p, &mut st, &rng, &mut forger, None, NOW + 2);
    assert_eq!(r.err().map(PortalError::code), Some("bad_signature"));
    assert_eq!(st.sessions.len(), 1, "no session was made");
}

#[test]
fn sign_in_is_rate_limited_per_address_on_a_monotonic_clock() {
    let rng = CounterRng::default();
    let mut p = Portal::new(PortalConfig::new(rp()), &CounterRng::default());
    for _ in 0..10 {
        assert!(p.begin_signin(&rng, NOW, "192.0.2.1").is_ok());
    }
    assert!(matches!(
        p.begin_signin(&rng, NOW, "192.0.2.1"),
        Err(PortalError::RateLimited(_))
    ));
    assert!(
        p.begin_signin(&rng, NOW, "192.0.2.2").is_ok(),
        "another address is not blocked"
    );
    // the wall clock `now` does not refill the bucket; the monotonic one does
    assert!(matches!(
        p.begin_signin(&rng, NOW + 10 * DAY_MS, "192.0.2.1"),
        Err(PortalError::RateLimited(_))
    ));
    p.advance_mono(60_000);
    assert!(p.begin_signin(&rng, NOW, "192.0.2.1").is_ok());
}

#[test]
fn strangers_cannot_lock_the_owner_out_with_failures() {
    let (mut p, mut st, rng, mut a, _) = {
        let mut cfg = PortalConfig::new(rp());
        cfg.overall_burst = 3;
        cfg.overall_per_min = 1;
        let mut p = Portal::new(cfg, &CounterRng::default());
        let mut st = PortalState::default();
        let rng = CounterRng::default();
        let link = p
            .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
            .unwrap();
        let a = phone();
        let s = enrol(&mut p, &mut st, &rng, &link, &a, NOW).unwrap();
        (p, st, rng, a, s)
    };
    // failures from many addresses use up the overall bucket
    let mut codes = Vec::new();
    for i in 0..5 {
        let mut forger = Authenticator::ed25519(8, b"phone-credential-id-0001");
        let ip = format!("198.51.100.{i}");
        let b = p.begin_signin(&rng, NOW, &ip).unwrap();
        let ch = b64::decode(&b.challenge_b64).unwrap();
        let x = forger.assert(&rp(), &ch);
        let r = p.finish_signin(
            &mut st,
            &AssertionAnswer {
                challenge_id: &b.id,
                credential_id: &x.credential_id,
                authenticator_data: &x.authenticator_data,
                client_data_json: &x.client_data_json,
                signature: &x.signature,
            },
            None,
            &rng,
            NOW,
            &ip,
        );
        codes.push(r.err().map(PortalError::code));
    }
    assert_eq!(codes[0], Some("bad_signature"));
    assert_eq!(codes[4], Some("rate_limited"), "the flood is slowed");
    // ...but the real owner still signs in
    let s = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 1).unwrap();
    assert!(who(&p, &st, &s, NOW + 2).is_ok());
}

#[test]
fn guessing_enrol_links_costs_nothing_and_finds_nothing() {
    let mut p = portal();
    let mut st = PortalState::default();
    let rng = CounterRng::default();
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::First, false, NOW)
        .unwrap();
    for _ in 0..50 {
        let guess = format!("{ENROL_LINK}{}", "Z".repeat(43));
        assert_eq!(
            p.begin_enrol(&st, &guess, &rng, NOW, ADDR).err(),
            Some(PortalError::BadLink)
        );
    }
    assert!(
        p.begin_enrol(&st, &link, &rng, NOW, ADDR).is_ok(),
        "no token was spent"
    );
}

#[test]
fn the_client_key_is_the_real_address() {
    fn ck(peer: &str, xff: Option<&str>) -> String {
        client_key(peer.parse::<std::net::IpAddr>().unwrap(), xff)
    }
    // from the proxy on this machine: the last X-Forwarded-For entry is the
    // one Caddy added
    assert_eq!(
        ck("127.0.0.1", Some("203.0.113.9, 192.0.2.44")),
        "192.0.2.44"
    );
    assert_eq!(ck("127.0.0.1", Some("192.0.2.44")), "192.0.2.44");
    assert_eq!(ck("::1", Some("192.0.2.44")), "192.0.2.44");
    assert_eq!(
        ck("::ffff:127.0.0.1", Some("192.0.2.44")),
        "192.0.2.44",
        "a mapped loopback peer is still the proxy"
    );
    // junk or missing header: the peer
    assert_eq!(ck("127.0.0.1", Some("not an ip")), "127.0.0.1");
    assert_eq!(ck("127.0.0.1", None), "127.0.0.1");
    // a peer that is not the proxy cannot choose its own key
    assert_eq!(ck("192.0.2.7", Some("203.0.113.9")), "192.0.2.7");
    // IPv4-mapped IPv6 clients key like their IPv4 address
    assert_eq!(ck("127.0.0.1", Some("::ffff:192.0.2.44")), "192.0.2.44");
    assert_eq!(ck("::ffff:192.0.2.7", None), "192.0.2.7");
    // IPv6 clients share a bucket per /64
    assert_eq!(
        ck("::1", Some("2001:db8:1:2:aaaa::1")),
        ck("::1", Some("2001:db8:1:2:bbbb::9"))
    );
    // the whole header value, several hops: the last entry still wins, and
    // padding around it does not matter
    assert_eq!(
        ck(
            "127.0.0.1",
            Some("198.51.100.1,203.0.113.9 ,  192.0.2.44  ")
        ),
        "192.0.2.44"
    );
    // a trailing comma leaves an empty last entry: not an address, so the peer
    assert_eq!(ck("127.0.0.1", Some("192.0.2.44,")), "127.0.0.1");
    assert_ne!(
        ck("::1", Some("2001:db8:1:2::1")),
        ck("::1", Some("2001:db8:1:3::1"))
    );
}

/// Strangers make 300 sign-in starts (each from its own address) and 300
/// guesses at enrol links between Flynn's begin and finish.
fn flood(p: &mut Portal, st: &PortalState, rng: &CounterRng) {
    for i in 0..300 {
        let ip = format!("203.0.{}.{}", i / 250, i % 250);
        p.begin_signin(rng, NOW, &ip).unwrap();
        let guess = format!("{ENROL_LINK}{}", "Y".repeat(43));
        assert_eq!(
            p.begin_enrol(st, &guess, rng, NOW, &ip).err(),
            Some(PortalError::BadLink)
        );
    }
}

#[test]
fn a_flood_of_strangers_cannot_push_out_the_owners_sign_in() {
    let (mut p, mut st, rng, mut a, _) = enrolled();
    let i = p.begin_signin(&rng, NOW + 1, ADDR).unwrap();
    let ch = b64::decode(&i.challenge_b64).unwrap();
    let x = a.assert(&rp(), &ch);
    flood(&mut p, &st, &rng);
    let s = p
        .finish_signin(
            &mut st,
            &AssertionAnswer {
                challenge_id: &i.id,
                credential_id: &x.credential_id,
                authenticator_data: &x.authenticator_data,
                client_data_json: &x.client_data_json,
                signature: &x.signature,
            },
            None,
            &rng,
            NOW + 2,
            ADDR,
        )
        .unwrap();
    assert!(who(&p, &st, &s, NOW + 3).is_ok());
}

#[test]
fn a_flood_cannot_push_out_a_reauth_or_a_recovery_enrol() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;

    // reauth in flight
    let ri = p.begin_reauth(&st, &me, &rng, NOW + 2, ADDR).unwrap();
    let ch = b64::decode(&ri.challenge_b64).unwrap();
    let x = a.assert(&rp(), &ch);
    // recovery enrol in flight
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, false, NOW + 2)
        .unwrap();
    let ei = p.begin_enrol(&st, &link, &rng, NOW + 2, ADDR).unwrap();
    let ech = b64::decode(&ei.challenge_b64).unwrap();
    let new = laptop();
    let r = new.register(&rp(), &ech, Fmt::None);

    flood(&mut p, &st, &rng);

    let proof = p.finish_reauth(
        &mut st,
        &me,
        &AssertionAnswer {
            challenge_id: &ri.id,
            credential_id: &x.credential_id,
            authenticator_data: &x.authenticator_data,
            client_data_json: &x.client_data_json,
            signature: &x.signature,
        },
        NOW + 3,
        ADDR,
    );
    assert!(proof.is_ok(), "{:?}", proof.err());
    let s2 = p.finish_enrol(
        &mut st,
        &link,
        &RegistrationAnswer {
            challenge_id: &ei.id,
            client_data_json: &r.client_data_json,
            attestation_object: &r.attestation_object,
        },
        "laptop",
        &rng,
        NOW + 3,
        ADDR,
    );
    assert!(s2.is_ok(), "{:?}", s2.err());
}

#[test]
fn a_revoking_recovery_works_even_with_a_full_passkey_list() {
    let fill = |st: &mut PortalState| {
        while st.passkeys.len() < MAX_PASSKEYS {
            let n = st.passkeys.len();
            st.passkeys.push(Passkey {
                id: format!("fake{n:08}"),
                credential_id: format!("ZmFrZQ{n}"),
                alg: "eddsa".into(),
                key: "AA".into(),
                counter: 0,
                created: NOW,
                last_used: None,
                label: format!("fake {n}"),
                backup_eligible: false,
            });
        }
    };
    // revoking: the cap does not stop it, and only the new passkey is left
    let (mut p, mut st, rng, _a, _s) = enrolled();
    fill(&mut st);
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, true, NOW + 2)
        .unwrap();
    let s = enrol(&mut p, &mut st, &rng, &link, &laptop(), NOW + 3).unwrap();
    assert_eq!(st.passkeys.len(), 1);
    assert_eq!(st.passkeys[0].id, s.passkey_id);

    // keeping the others: the cap holds
    let (mut p, mut st, rng, _a, _s) = enrolled();
    fill(&mut st);
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, false, NOW + 2)
        .unwrap();
    assert_eq!(
        enrol(&mut p, &mut st, &rng, &link, &laptop(), NOW + 3).err(),
        Some(PortalError::TooManyPasskeys)
    );
}

#[test]
fn routes_keep_the_two_credentials_apart() {
    let (p, st, _rng, _a, s) = enrolled();
    let c = cookie_of(&s);
    let agent_token = format!("Bearer {}{}", crate::secret::ACCESS, "C".repeat(43));
    // a Portal session on a Portal route
    let ok = RequestCreds {
        cookie: Some(&c),
        authorization: None,
    };
    assert!(p.authenticate(&st, &ok, NOW + 1).is_ok());
    // an agent token on a Portal route, alone or beside the cookie
    for creds in [
        RequestCreds {
            cookie: None,
            authorization: Some(&agent_token),
        },
        RequestCreds {
            cookie: Some(&c),
            authorization: Some(&agent_token),
        },
    ] {
        assert_eq!(
            p.authenticate(&st, &creds, NOW + 1),
            Err(RouteRefusal::AgentCredentialOnPortalRoute)
        );
    }
    // the Portal cookie on an agent route
    let creds = RequestCreds {
        cookie: Some(&c),
        authorization: Some(&agent_token),
    };
    assert_eq!(
        agent_bearer(&creds),
        Err(RouteRefusal::PortalCredentialOnAgentRoute)
    );
    // writer names
    let who = p.authenticate(&st, &ok, NOW + 1).unwrap().principal;
    let stamp = Stamp::new(Principal::Portal(who), Some("claude"));
    assert_eq!((stamp.writer_name(), stamp.role()), ("flynn", Role::Human));
}

#[test]
fn state_survives_the_store() {
    let dir = {
        let mut b = [0u8; 8];
        crate::Rng::fill(&crate::OsRng, &mut b);
        std::env::temp_dir()
            .join(format!("flynnos-portal-flow-{}", crate::secret::hex(&b)))
            .join("auth")
    };
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    let store = PortalStore::new(crate::AuthDir::open(&dir).unwrap());
    let mut p = portal();
    let rng = CounterRng::default();
    let link = store
        .update(|st| p.mint_enrol_link(&owner(), st, &rng, LinkKind::First, false, NOW))
        .unwrap()
        .unwrap();
    let s = store
        .update(|st| enrol(&mut p, st, &rng, &link, &phone(), NOW))
        .unwrap()
        .unwrap();
    let st = store.read().unwrap();
    assert_eq!(st.generation, 2);
    assert!(
        who(&p, &st, &s, NOW + 1).is_ok(),
        "a fresh read still knows it"
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn security_page_lists_everything_and_leaks_nothing() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    signin(&mut p, &mut st, &rng, &mut a, None, NOW + 2).unwrap();
    let mut grants = crate::State::default();
    grants.grants.push(crate::state::Grant {
        id: "0123456789ab".into(),
        client_id: "claude-web".into(),
        label: "main".into(),
        agent: "remote-claude.work".into(),
        scopes: crate::ScopeSet::full_agent(),
        resource: "https://mcp.example.test/mcp".into(),
        created: NOW,
        ends: i64::MAX,
        last_used: NOW + 5,
        approved_by: "pin".into(),
        refresh: crate::state::Refresh {
            hash: "aa".repeat(32),
            expires: NOW + 1000,
            generation: 1,
            prev_hash: Some("bb".repeat(32)),
            rotated_at: 0,
            grace_used: 0,
            retired: vec!["cc".repeat(32)],
        },
        access: vec![crate::state::Access {
            hash: "dd".repeat(32),
            expires: NOW + 1000,
            generation: 1,
            scopes: crate::ScopeSet::full_agent(),
        }],
        revoked: None,
    });
    let page = security_page(&st, &grants, &s.session_id);
    assert_eq!(page.passkeys.len(), 1);
    assert_eq!(page.sessions.len(), 2);
    assert_eq!(page.sessions.iter().filter(|r| r.current).count(), 1);
    assert_eq!(page.sessions[0].passkey_label, "test device");
    assert_eq!(page.tokens.len(), 1);
    assert_eq!(page.tokens[0].last_used, NOW + 5);

    // M6: nothing token-shaped anywhere in what the page returns
    let json = serde_json::to_value(&page).unwrap();
    assert!(crate::leak_scan::scan_json(&json).is_empty(), "{json}");
    // and the scanner does see a planted secret in the same shape
    let mut planted = json.clone();
    planted["tokens"][0]["label"] = serde_json::json!(format!("fos_at_{}", "Q".repeat(43)));
    assert_eq!(
        crate::leak_scan::scan_json(&planted),
        vec!["$.tokens[0].label".to_string()]
    );

    let me = who(&p, &st, &s, NOW + 8).unwrap().principal;
    let proof = reauth(&mut p, &mut st, &rng, &mut a, &me, NOW + 9);
    assert_eq!(
        revoke_token(&st, &mut grants, &me, proof, "0123456789ab", NOW + 9),
        Ok(true)
    );
    assert!(security_page(&st, &grants, "").tokens.is_empty());
    let proof = reauth(&mut p, &mut st, &rng, &mut a, &me, NOW + 10);
    assert_eq!(
        revoke_token(&st, &mut grants, &me, proof, "0123456789ab", NOW + 10),
        Ok(false)
    );
}
