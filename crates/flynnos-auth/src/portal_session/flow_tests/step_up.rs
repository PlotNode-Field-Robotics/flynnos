//! A fresh passkey check for one action (FT-466): its action, once, fresh,
//! its session, its session's own passkey. Synthetic keys only.

use super::{ADDR, NOW, enrol, enrolled, laptop, owner, phone, rp, signin, who};
use crate::portal_session::*;
use flynnos_webauthn::synth::{Assertion, Authenticator};
use flynnos_webauthn::{Error, Issued, b64};

fn action(c: char) -> String {
    c.to_string().repeat(64)
}

/// Sign the challenge of `issued` with `a`, as the browser would.
fn answer_for(a: &mut Authenticator, issued: &Issued) -> Assertion {
    let ch = b64::decode(&issued.challenge_b64).unwrap();
    a.assert(&rp(), &ch)
}

fn answer<'a>(challenge_id: &'a str, x: &'a Assertion) -> AssertionAnswer<'a> {
    AssertionAnswer {
        challenge_id,
        credential_id: &x.credential_id,
        authenticator_data: &x.authenticator_data,
        client_data_json: &x.client_data_json,
        signature: &x.signature,
    }
}

#[allow(clippy::too_many_arguments)] // one flat call per request field
fn finish(
    p: &mut Portal,
    st: &mut PortalState,
    me: &PortalPrincipal,
    act: &str,
    challenge_id: &str,
    x: &Assertion,
    now: i64,
) -> Result<StepUp, PortalError> {
    p.finish_step_up(st, me, act, &answer(challenge_id, x), now, ADDR)
}

#[test]
fn a_step_up_approves_its_one_action_with_the_sessions_own_passkey() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let act = action('a');
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 2, ADDR)
        .unwrap();
    let x = answer_for(&mut a, &i);
    let ok = finish(&mut p, &mut st, &me, &act, &i.id, &x, NOW + 3).unwrap();
    assert_eq!(ok.session_id(), me.session_id());
    assert_eq!(ok.action(), act);
    assert_eq!(ok.at_ms(), NOW + 3);
    assert!(ok.fresh(NOW + 3));
    assert_eq!(
        Some(ok.credential_id().to_string()),
        Portal::session_credential(&st, &me)
    );
    assert_eq!(
        Some(ok.passkey_id().to_string()),
        Portal::session_passkey_id(&st, &me)
    );
    assert_ne!(ok.passkey_id(), ok.credential_id());
}

#[test]
fn a_replayed_step_up_is_refused() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let act = action('a');
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 2, ADDR)
        .unwrap();
    let x = answer_for(&mut a, &i);
    assert!(finish(&mut p, &mut st, &me, &act, &i.id, &x, NOW + 3).is_ok());
    assert_eq!(
        finish(&mut p, &mut st, &me, &act, &i.id, &x, NOW + 4).err(),
        Some(PortalError::Webauthn(Error::ChallengeUnknown)),
        "the nonce is used up"
    );
}

#[test]
fn a_stale_step_up_is_refused() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let act = action('a');
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 2, ADDR)
        .unwrap();
    let x = answer_for(&mut a, &i);
    let late = NOW + 3 + STEP_UP_TTL_MS;
    assert_eq!(
        finish(&mut p, &mut st, &me, &act, &i.id, &x, late).err(),
        Some(PortalError::Webauthn(Error::ChallengeExpired))
    );
}

#[test]
fn a_step_up_for_action_a_cannot_approve_action_b() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let i = p
        .begin_step_up(&st, &me, &action('a'), &rng, NOW + 2, ADDR)
        .unwrap();
    let x = answer_for(&mut a, &i);
    assert_eq!(
        finish(&mut p, &mut st, &me, &action('b'), &i.id, &x, NOW + 3).err(),
        Some(PortalError::Webauthn(Error::ChallengeWrongBinding))
    );
    // and it is used up: action A cannot use it afterwards either
    assert!(finish(&mut p, &mut st, &me, &action('a'), &i.id, &x, NOW + 4).is_err());
}

#[test]
fn a_step_up_is_bound_to_its_session_and_is_never_a_reauth() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let s2 = signin(&mut p, &mut st, &rng, &mut a, None, NOW + 2).unwrap();
    let other = who(&p, &st, &s2, NOW + 3).unwrap().principal;
    let act = action('a');
    // another session cannot finish this session's step-up
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 4, ADDR)
        .unwrap();
    let x = answer_for(&mut a, &i);
    assert!(finish(&mut p, &mut st, &other, &act, &i.id, &x, NOW + 5).is_err());
    // a step-up challenge does not pass as a re-check
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 6, ADDR)
        .unwrap();
    let x = answer_for(&mut a, &i);
    assert!(
        p.finish_reauth(&mut st, &me, &answer(&i.id, &x), NOW + 7, ADDR)
            .is_err()
    );
    // nor a re-check as a step-up
    let r = p.begin_reauth(&st, &me, &rng, NOW + 8, ADDR).unwrap();
    let x = answer_for(&mut a, &r);
    assert!(finish(&mut p, &mut st, &me, &act, &r.id, &x, NOW + 9).is_err());
}

#[test]
fn a_step_up_takes_only_the_passkey_the_session_signed_in_with() {
    let (mut p, mut st, rng, _a, _s) = enrolled();
    // a second passkey, kept alongside the first
    let link = p
        .mint_enrol_link(&owner(), &mut st, &rng, LinkKind::Recovery, false, NOW + 1)
        .unwrap();
    let mut second = laptop();
    enrol(&mut p, &mut st, &rng, &link, &second, NOW + 2).unwrap();
    let mut first = phone();
    first.counter = st.passkeys[0].counter;
    let s1 = signin(&mut p, &mut st, &rng, &mut first, None, NOW + 3).unwrap();
    let me = who(&p, &st, &s1, NOW + 4).unwrap().principal;
    let act = action('c');
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 5, ADDR)
        .unwrap();
    // the other enrolled passkey answers: refused
    second.counter = st.passkeys[1].counter;
    let x = answer_for(&mut second, &i);
    assert_eq!(
        finish(&mut p, &mut st, &me, &act, &i.id, &x, NOW + 6).err(),
        Some(PortalError::UnknownCredential)
    );
    // its own passkey works
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 7, ADDR)
        .unwrap();
    let x = answer_for(&mut first, &i);
    assert!(finish(&mut p, &mut st, &me, &act, &i.id, &x, NOW + 8).is_ok());
}

#[test]
fn a_step_up_needs_a_plain_hex_action() {
    let (mut p, st, rng, _a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    assert!(
        p.begin_step_up(&st, &me, "not:hex", &rng, NOW + 2, ADDR)
            .is_err()
    );
}

#[test]
fn a_step_up_signed_without_user_verification_is_refused() {
    let (mut p, mut st, rng, mut a, s) = enrolled();
    let me = who(&p, &st, &s, NOW + 1).unwrap().principal;
    let act = action('a');
    let i = p
        .begin_step_up(&st, &me, &act, &rng, NOW + 2, ADDR)
        .unwrap();
    // the passkey signs, but the user was not verified (no Face ID / PIN)
    a.uv = false;
    let x = answer_for(&mut a, &i);
    assert_eq!(
        finish(&mut p, &mut st, &me, &act, &i.id, &x, NOW + 3).err(),
        Some(PortalError::Webauthn(Error::UserNotVerified)),
        "a touch without user verification approves nothing"
    );
    // and the challenge is used up, so the same answer, now verified, fails
    a.uv = true;
    let x = answer_for(&mut a, &i);
    assert!(finish(&mut p, &mut st, &me, &act, &i.id, &x, NOW + 4).is_err());
}
