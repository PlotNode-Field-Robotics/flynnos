//! The extension authorize tap (F-064.5): a passkey answer bound to one
//! authorize request, which mints a code only for that request. Synthetic
//! keys and a made-up extension id only.

use super::{ADDR, NOW, enrolled, laptop, rp, signin};
use crate::portal_session::ext::{self, AuthorizeParams, AuthorizeRequest, ExtScope, ExtState};
use crate::portal_session::*;
use crate::secret;
use flynnos_webauthn::synth::{Assertion, Authenticator};
use flynnos_webauthn::{Issued, b64};

const EXT: &str = "abcdefghijklmnopabcdefghijklmnop";
const VERIFIER: &str = "a-synthetic-pkce-verifier-of-enough-length-0123456789";

fn request(scope: &str) -> AuthorizeRequest {
    let r = ext::redirect_base(EXT);
    let c = secret::s256(VERIFIER);
    AuthorizeRequest::check(
        &AuthorizeParams {
            client_id: EXT,
            redirect_uri: &r,
            scope,
            state: "st-1",
            code_challenge: &c,
            code_challenge_method: "S256",
        },
        &[EXT.to_string()],
    )
    .unwrap()
}

fn tap(a: &mut Authenticator, issued: &Issued) -> Assertion {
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

#[test]
fn one_tap_approves_one_request_and_mints_a_working_token() {
    let (mut p, mut st, rng, mut a, _s) = enrolled();
    let req = request("capture codex-upload digest-read");
    let i = p.begin_ext_authorize(&req, &rng, NOW, ADDR).unwrap();
    let x = tap(&mut a, &i);
    let pk = p
        .finish_ext_authorize(&mut st, &req, &answer(&i.id, &x), NOW, ADDR)
        .unwrap();
    assert_eq!(pk, st.passkeys[0].id);

    let mut es = ExtState::default();
    let code = ext::mint_code(&mut es, &req, &pk, &rng, NOW);
    let r = ext::redirect_base(EXT);
    let t = ext::exchange(
        &mut es,
        &ext::TokenRequest {
            grant_type: "authorization_code",
            code: &code,
            code_verifier: VERIFIER,
            redirect_uri: &r,
            client_id: EXT,
        },
        &[EXT.to_string()],
        &rng,
        NOW,
    )
    .unwrap();
    let ok = ext::check(
        &es,
        &st,
        &[EXT.to_string()],
        t.value(),
        ExtScope::Capture,
        NOW,
    );
    assert!(ok.is_ok());

    // the same answer again is a replay
    assert!(
        p.finish_ext_authorize(&mut st, &req, &answer(&i.id, &x), NOW, ADDR)
            .is_err()
    );
}

#[test]
fn a_tap_for_one_request_cannot_approve_another() {
    let (mut p, mut st, rng, mut a, _s) = enrolled();
    let asked = request("digest-read");
    let wider = request("capture codex-upload digest-read");
    let i = p.begin_ext_authorize(&asked, &rng, NOW, ADDR).unwrap();
    let x = tap(&mut a, &i);
    assert!(
        p.finish_ext_authorize(&mut st, &wider, &answer(&i.id, &x), NOW, ADDR)
            .is_err(),
        "the passkey approved digest-read only"
    );
}

#[test]
fn sign_in_and_authorize_challenges_do_not_cross() {
    let (mut p, mut st, rng, mut a, _s) = enrolled();
    let req = request("capture");
    // a sign-in challenge answered, then offered as an authorize
    let i = p.begin_signin(&rng, NOW, ADDR).unwrap();
    let x = tap(&mut a, &i);
    assert!(
        p.finish_ext_authorize(&mut st, &req, &answer(&i.id, &x), NOW, ADDR)
            .is_err()
    );
    // an authorize challenge answered, then offered as a sign-in
    let i = p.begin_ext_authorize(&req, &rng, NOW, ADDR).unwrap();
    let x = tap(&mut a, &i);
    assert!(
        p.finish_signin(&mut st, &answer(&i.id, &x), None, &rng, NOW, ADDR)
            .is_err(),
        "an authorize tap never starts a session"
    );
    assert_eq!(st.sessions.len(), 1, "only the enrol session exists");
}

#[test]
fn an_unknown_passkey_or_a_stale_answer_gets_nothing() {
    let (mut p, mut st, rng, _a, _s) = enrolled();
    let req = request("capture");
    let mut stranger = laptop();
    let i = p.begin_ext_authorize(&req, &rng, NOW, ADDR).unwrap();
    let x = tap(&mut stranger, &i);
    assert_eq!(
        p.finish_ext_authorize(&mut st, &req, &answer(&i.id, &x), NOW, ADDR),
        Err(PortalError::UnknownCredential)
    );
    let (mut p, mut st, rng, mut a, _s) = enrolled();
    let i = p.begin_ext_authorize(&req, &rng, NOW, ADDR).unwrap();
    let x = tap(&mut a, &i);
    let late = NOW + flynnos_webauthn::challenge::DEFAULT_TTL_MS + 1;
    assert!(
        p.finish_ext_authorize(&mut st, &req, &answer(&i.id, &x), late, ADDR)
            .is_err()
    );
    // and signing in still works afterwards
    assert!(signin(&mut p, &mut st, &rng, &mut a, None, late).is_ok());
}
