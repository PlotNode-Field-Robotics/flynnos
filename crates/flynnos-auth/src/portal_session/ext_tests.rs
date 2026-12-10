//! The extension token without the passkey step (that half is in
//! `flow_tests/ext.rs`): the request check, the code, the token, scopes,
//! expiry, revocation and the hash-only store. Synthetic ids only.

use super::*;
use crate::CounterRng;
use crate::leak_scan;
use crate::portal_session::model::Passkey;

const NOW: i64 = 5_000_000;
/// A made-up extension id (32 letters a to p).
const EXT: &str = "abcdefghijklmnopabcdefghijklmnop";
const OTHER: &str = "ponmlkjihgfedcbaponmlkjihgfedcba";
const VERIFIER: &str = "a-synthetic-pkce-verifier-of-enough-length-0123456789";

fn registered() -> Vec<String> {
    vec![EXT.to_string()]
}

fn redirect() -> String {
    redirect_base(EXT)
}

fn params<'a>(redirect: &'a str, challenge: &'a str) -> AuthorizeParams<'a> {
    AuthorizeParams {
        client_id: EXT,
        redirect_uri: redirect,
        scope: "capture codex-upload digest-read",
        state: "state-0123",
        code_challenge: challenge,
        code_challenge_method: "S256",
    }
}

fn request() -> AuthorizeRequest {
    let r = redirect();
    let c = secret::s256(VERIFIER);
    AuthorizeRequest::check(&params(&r, &c), &registered()).unwrap()
}

fn request_with_scope(scope: &str) -> AuthorizeRequest {
    let r = redirect();
    let c = secret::s256(VERIFIER);
    let mut p = params(&r, &c);
    p.scope = scope;
    AuthorizeRequest::check(&p, &registered()).unwrap()
}

/// A portal state with the one passkey that approves the codes here.
fn portal() -> PortalState {
    PortalState {
        passkeys: vec![Passkey {
            id: "pk0001".into(),
            credential_id: "AAEC".into(),
            alg: "eddsa".into(),
            key: "AQEB".into(),
            counter: 0,
            created: 1,
            last_used: None,
            label: "test phone".into(),
            backup_eligible: false,
        }],
        ..PortalState::default()
    }
}

fn token_req<'a>(code: &'a str, redirect: &'a str) -> TokenRequest<'a> {
    TokenRequest {
        grant_type: "authorization_code",
        code,
        code_verifier: VERIFIER,
        redirect_uri: redirect,
        client_id: EXT,
    }
}

/// Mint a code for `req` and trade it: the whole flow after the tap.
fn token_for(st: &mut ExtState, rng: &CounterRng, req: &AuthorizeRequest, now: i64) -> Minted {
    let code = mint_code(st, req, "pk0001", rng, now);
    let r = redirect();
    exchange(st, &token_req(&code, &r), &registered(), rng, now).unwrap()
}

#[test]
fn scopes_parse_strictly() {
    assert_eq!(
        parse_scopes("digest-read capture capture").unwrap(),
        vec![ExtScope::Capture, ExtScope::DigestRead]
    );
    for bad in [
        "",
        "  ",
        "capture admin",
        "Capture",
        "flynnos:write",
        "owner",
    ] {
        assert_eq!(parse_scopes(bad), Err(ExtError::BadScope), "{bad:?}");
    }
    assert_eq!(
        parse_scopes(&"capture ".repeat(200)),
        Err(ExtError::BadScope),
        "too long"
    );
    assert_eq!(
        scope_string(&ExtScope::ALL),
        "capture codex-upload digest-read"
    );
}

#[test]
fn only_a_registered_extension_and_its_own_redirect() {
    let r = redirect();
    let c = secret::s256(VERIFIER);
    let reg = registered();
    let mut p = params(&r, &c);
    p.client_id = OTHER;
    assert_eq!(
        AuthorizeRequest::check(&p, &reg),
        Err(ExtError::UnknownClient)
    );
    let other_redirect = redirect_base(OTHER);
    let p = params(&other_redirect, &c);
    assert_eq!(
        AuthorizeRequest::check(&p, &reg),
        Err(ExtError::BadRedirect)
    );
    for bad in [
        "abcdefghijklmnopabcdefghijklmnoq",
        "ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP",
        "abc",
        "",
    ] {
        assert!(!extension_id_ok(bad), "{bad}");
        let mut p = params(&r, &c);
        p.client_id = bad;
        assert_eq!(
            AuthorizeRequest::check(&p, &[bad.to_string()]),
            Err(ExtError::UnknownClient)
        );
    }
    for bad in [
        format!("{r}?x=1"),
        format!("{r}#x"),
        format!("{r}../evil"),
        format!("{r}a//b"),
        format!("http://{EXT}.chromiumapp.org/"),
        format!("https://{EXT}.chromiumapp.org.evil.example/"),
        format!("https://evil.example/{EXT}.chromiumapp.org/"),
        "https://portal.example.test/".to_string(),
    ] {
        assert!(!redirect_ok(EXT, &bad), "{bad}");
    }
    assert!(redirect_ok(EXT, &r));
    assert!(redirect_ok(EXT, &format!("{r}cb")));
}

#[test]
fn the_rest_of_the_request_is_checked() {
    let r = redirect();
    let c = secret::s256(VERIFIER);
    let reg = registered();
    let mut p = params(&r, &c);
    p.code_challenge_method = "plain";
    assert_eq!(AuthorizeRequest::check(&p, &reg), Err(ExtError::BadRequest));
    let mut p = params(&r, &c);
    p.code_challenge = "short";
    assert_eq!(AuthorizeRequest::check(&p, &reg), Err(ExtError::BadRequest));
    for bad in ["", "a b", "a&b", "a#b", &"s".repeat(MAX_STATE + 1)] {
        let mut p = params(&r, &c);
        p.state = bad;
        assert_eq!(
            AuthorizeRequest::check(&p, &reg),
            Err(ExtError::BadRequest),
            "{bad:?}"
        );
    }
    let mut p = params(&r, &c);
    p.scope = "capture everything";
    assert_eq!(AuthorizeRequest::check(&p, &reg), Err(ExtError::BadScope));
}

#[test]
fn the_digest_names_every_field() {
    let a = request();
    let b = request_with_scope("capture");
    assert_ne!(a.digest(), b.digest(), "another scope, another digest");
    let r = redirect();
    let c = secret::s256("another-synthetic-verifier-of-enough-length-000000");
    let other = AuthorizeRequest::check(&params(&r, &c), &registered()).unwrap();
    assert_ne!(a.digest(), other.digest(), "another challenge");
    let path = format!("{r}cb");
    let c1 = secret::s256(VERIFIER);
    let other = AuthorizeRequest::check(&params(&path, &c1), &registered()).unwrap();
    assert_ne!(a.digest(), other.digest(), "another redirect");
    assert_eq!(
        a.digest(),
        request().digest(),
        "the same request, the same digest"
    );
    assert_eq!(a.digest().len(), 64);
}

#[test]
fn a_code_trades_once_for_a_token_with_its_scopes() {
    let rng = CounterRng::default();
    let mut st = ExtState::default();
    let req = request_with_scope("capture digest-read");
    let code = mint_code(&mut st, &req, "pk0001", &rng, NOW);
    assert!(secret::shaped(&code, secret::EXT_CODE));
    assert!(
        req.redirect_with_code(&code)
            .starts_with(&format!("{}?code=fos_xc_", redirect()))
    );
    let r = redirect();
    let t = exchange(
        &mut st,
        &token_req(&code, &r),
        &registered(),
        &rng,
        NOW + 10,
    )
    .unwrap();
    assert!(secret::shaped(t.value(), secret::EXT_TOKEN));
    assert_eq!(t.scopes, vec![ExtScope::Capture, ExtScope::DigestRead]);
    assert_eq!(t.expires_in_s, 1800, "30 minutes");
    assert!(
        !format!("{t:?}").contains(t.value()),
        "Debug hides the value"
    );
    assert!(st.codes.is_empty(), "the code is used up");
    // a second trade of the same code gets nothing
    assert_eq!(
        exchange(
            &mut st,
            &token_req(&code, &r),
            &registered(),
            &rng,
            NOW + 11
        )
        .unwrap_err(),
        ExtError::BadGrant
    );
    let ps = portal();
    let who = check(
        &st,
        &ps,
        &registered(),
        t.value(),
        ExtScope::Capture,
        NOW + 20,
    )
    .unwrap();
    assert_eq!(who.token_id(), t.id);
    assert_eq!(who.client_id(), EXT);
    assert!(
        check(
            &st,
            &ps,
            &registered(),
            t.value(),
            ExtScope::DigestRead,
            NOW + 20
        )
        .is_ok()
    );
}

#[test]
fn a_bad_trade_still_burns_the_code() {
    let rng = CounterRng::default();
    let reg = registered();
    let r = redirect();
    let mut st = ExtState::default();
    let req = request();

    // wrong verifier
    let code = mint_code(&mut st, &req, "pk0001", &rng, NOW);
    let mut bad = token_req(&code, &r);
    bad.code_verifier = "a-different-synthetic-verifier-of-enough-length-99";
    assert_eq!(
        exchange(&mut st, &bad, &reg, &rng, NOW).unwrap_err(),
        ExtError::BadGrant
    );
    assert_eq!(
        exchange(&mut st, &token_req(&code, &r), &reg, &rng, NOW).unwrap_err(),
        ExtError::BadGrant,
        "the right verifier after a wrong one finds nothing"
    );

    // another extension, another redirect
    let code = mint_code(&mut st, &req, "pk0001", &rng, NOW);
    let mut bad = token_req(&code, &r);
    bad.client_id = OTHER;
    assert_eq!(
        exchange(&mut st, &bad, &reg, &rng, NOW).unwrap_err(),
        ExtError::BadGrant
    );
    let code = mint_code(&mut st, &req, "pk0001", &rng, NOW);
    let path = format!("{r}cb");
    let bad = token_req(&code, &path);
    assert_eq!(
        exchange(&mut st, &bad, &reg, &rng, NOW).unwrap_err(),
        ExtError::BadGrant
    );

    // too late
    let code = mint_code(&mut st, &req, "pk0001", &rng, NOW);
    assert_eq!(
        exchange(
            &mut st,
            &token_req(&code, &r),
            &reg,
            &rng,
            NOW + EXT_CODE_TTL_MS + 1
        )
        .unwrap_err(),
        ExtError::BadGrant
    );

    // the extension was unregistered between the tap and the trade
    let code = mint_code(&mut st, &req, "pk0001", &rng, NOW);
    assert_eq!(
        exchange(&mut st, &token_req(&code, &r), &[], &rng, NOW).unwrap_err(),
        ExtError::BadGrant
    );
    assert!(st.codes.is_empty(), "every code above is gone");
    assert!(st.tokens.is_empty(), "and no token was made");

    // shapes and grant types
    let code = mint_code(&mut st, &req, "pk0001", &rng, NOW);
    let mut bad = token_req(&code, &r);
    bad.grant_type = "refresh_token";
    assert_eq!(
        exchange(&mut st, &bad, &reg, &rng, NOW).unwrap_err(),
        ExtError::UnsupportedGrant
    );
    let junk = token_req("fos_xc_short", &r);
    assert_eq!(
        exchange(&mut st, &junk, &reg, &rng, NOW).unwrap_err(),
        ExtError::BadGrant
    );
    let at = format!("{}{}", secret::ACCESS, "A".repeat(43));
    assert_eq!(
        exchange(&mut st, &token_req(&at, &r), &reg, &rng, NOW).unwrap_err(),
        ExtError::BadGrant,
        "an agent token is not a code"
    );
}

#[test]
fn every_scope_is_refused_unless_granted() {
    let rng = CounterRng::default();
    let ps = portal();
    let reg = registered();
    for granted in ExtScope::ALL {
        let mut st = ExtState::default();
        let t = token_for(&mut st, &rng, &request_with_scope(granted.name()), NOW);
        for need in ExtScope::ALL {
            let r = check(&st, &ps, &reg, t.value(), need, NOW + 1);
            if need == granted {
                assert!(r.is_ok(), "{granted:?} opens its own scope");
            } else {
                assert_eq!(
                    r,
                    Err(ExtRefusal::MissingScope),
                    "{granted:?} must not open {need:?}"
                );
            }
        }
    }
}

#[test]
fn a_token_expires() {
    let rng = CounterRng::default();
    let ps = portal();
    let reg = registered();
    let mut st = ExtState::default();
    let t = token_for(&mut st, &rng, &request(), NOW);
    let end = NOW + EXT_TOKEN_TTL_MS;
    assert!(check(&st, &ps, &reg, t.value(), ExtScope::Capture, end).is_ok());
    assert_eq!(
        check(&st, &ps, &reg, t.value(), ExtScope::Capture, end + 1),
        Err(ExtRefusal::Expired)
    );
    assert!(
        rows(&st, end + 1).is_empty(),
        "the page lists live tokens only"
    );
    // the next mint prunes it from the file
    let _ = token_for(&mut st, &rng, &request(), end + 2);
    assert_eq!(st.tokens.len(), 1);
}

#[test]
fn revoking_ends_a_token_at_once() {
    let rng = CounterRng::default();
    let ps = portal();
    let reg = registered();
    let mut st = ExtState::default();
    let a = token_for(&mut st, &rng, &request(), NOW);
    let b = token_for(&mut st, &rng, &request(), NOW + 1);
    assert!(revoke(&mut st, &a.id));
    assert!(!revoke(&mut st, &a.id), "already gone");
    assert!(!revoke(&mut st, "no-such-id"));
    assert_eq!(
        check(&st, &ps, &reg, a.value(), ExtScope::Capture, NOW + 2),
        Err(ExtRefusal::BadToken)
    );
    assert!(check(&st, &ps, &reg, b.value(), ExtScope::Capture, NOW + 2).is_ok());
    let _waiting = mint_code(&mut st, &request(), "pk0001", &rng, NOW + 3);
    assert_eq!(revoke_all(&mut st), 1);
    assert!(st.codes.is_empty(), "a waiting code dies too");
    assert_eq!(
        check(&st, &ps, &reg, b.value(), ExtScope::Capture, NOW + 4),
        Err(ExtRefusal::BadToken)
    );
}

#[test]
fn a_token_dies_with_its_passkey_or_its_registration() {
    let rng = CounterRng::default();
    let mut st = ExtState::default();
    let t = token_for(&mut st, &rng, &request(), NOW);
    let mut ps = portal();
    assert!(check(&st, &ps, &registered(), t.value(), ExtScope::Capture, NOW).is_ok());
    assert_eq!(
        check(&st, &ps, &[], t.value(), ExtScope::Capture, NOW),
        Err(ExtRefusal::BadToken),
        "the extension id was removed from the config"
    );
    ps.passkeys.clear();
    assert_eq!(
        check(&st, &ps, &registered(), t.value(), ExtScope::Capture, NOW),
        Err(ExtRefusal::BadToken),
        "the passkey that approved it was revoked"
    );
}

#[test]
fn other_credentials_are_not_extension_tokens() {
    let ps = portal();
    let st = ExtState::default();
    let reg = registered();
    for bad in [
        String::new(),
        "fos_xt_short".to_string(),
        format!("{}{}", secret::ACCESS, "A".repeat(43)),
        format!(
            "{}{}",
            crate::portal_session::PORTAL_SESSION,
            "A".repeat(43)
        ),
        format!("{}{}", secret::EXT_CODE, "A".repeat(43)),
        format!("{}{}", secret::EXT_TOKEN, "A".repeat(43)),
    ] {
        assert_eq!(
            check(&st, &ps, &reg, &bad, ExtScope::DigestRead, NOW),
            Err(ExtRefusal::BadToken),
            "{bad}"
        );
    }
}

#[test]
fn the_store_holds_hashes_only() {
    let rng = CounterRng::default();
    let mut st = ExtState::default();
    let t = token_for(&mut st, &rng, &request(), NOW);
    let code = mint_code(&mut st, &request(), "pk0001", &rng, NOW);
    let text = String::from_utf8(st.to_json()).unwrap();
    assert!(!text.contains(t.value()), "no token value in the file");
    assert!(!text.contains(&code), "no code in the file");
    assert!(!text.contains("fos_xt_") && !text.contains("fos_xc_"));
    assert!(text.contains(&secret::hash(t.value())));
    assert!(text.contains(&secret::hash(&code)));
    assert_eq!(ExtState::from_json(&text).unwrap(), st, "round trip");

    // the page rows carry no secret and nothing token-shaped
    let v = serde_json::to_value(rows(&st, NOW)).unwrap();
    assert!(leak_scan::scan_json(&v).is_empty(), "{v}");
    let row = &rows(&st, NOW)[0];
    assert_eq!(row.id, t.id);
    assert_eq!(row.client_id, EXT);
    assert_eq!(row.scopes, ["capture", "codex-upload", "digest-read"]);
}

#[test]
fn the_file_is_versioned_and_fails_closed() {
    let fixture = r#"{
  "format": 1,
  "generation": 2,
  "codes": [],
  "tokens": [
    {"id": "0a0b0c0d0e0f", "hash": "00", "client_id": "abcdefghijklmnopabcdefghijklmnop",
     "scopes": ["capture", "digest-read"], "passkey_id": "pk0001", "created": 1, "expires": 2}
  ]
}"#;
    let s = ExtState::from_json(fixture).unwrap();
    assert_eq!(
        s.tokens[0].scopes,
        vec![ExtScope::Capture, ExtScope::DigestRead]
    );
    assert!(ExtState::from_json(&fixture.replace("\"format\": 1", "\"format\": 2")).is_err());
    assert!(ExtState::from_json("").is_err());
    assert!(ExtState::from_json("{}").is_err());
    assert!(
        ExtState::from_json(&fixture.replace("\"capture\", ", "\"admin\", ")).is_err(),
        "an unknown scope in the file is refused, never dropped"
    );

    // on disk, under the auth dir's lock
    let mut b = [0u8; 8];
    crate::Rng::fill(&crate::OsRng, &mut b);
    let root = std::env::temp_dir().join(format!("flynnos-ext-test-{}", secret::hex(&b)));
    std::fs::create_dir_all(&root).unwrap();
    let dir = root.join("auth");
    let store = ExtStore::new(AuthDir::open(&dir).unwrap());
    assert_eq!(store.read().unwrap(), ExtState::default());
    let rng = CounterRng::default();
    let value = store
        .update(|st| token_for(st, &rng, &request(), NOW).value().to_string())
        .unwrap();
    let back = store.read().unwrap();
    assert_eq!(back.generation, 1);
    assert_eq!(back.tokens.len(), 1);
    let raw = std::fs::read_to_string(dir.join(FILE)).unwrap();
    assert!(!raw.contains(&value), "the value never reaches the disk");
    std::fs::write(dir.join(FILE), "{ not json").unwrap();
    assert!(store.read().is_err());
    assert!(store.update(|_| ()).is_err());
    let _ = std::fs::remove_dir_all(root);
}
