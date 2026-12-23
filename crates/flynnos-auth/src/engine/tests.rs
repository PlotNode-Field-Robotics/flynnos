use super::*;

type EditParams<'a> = &'a dyn Fn(&mut AuthorizeParams);
type EditToken<'a> = &'a dyn Fn(&mut TokenRequest);
use crate::client::tests::{claude, code_cli};
use crate::state::State;
use crate::{CounterRng, ScopeSet};

const ISS: &str = "https://mcp.example";
const RES: &str = "https://mcp.example/mcp";
const PIN_HASH: &str = "stored-hash";
const PIN: &str = "right pin 1";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const SRC: &str = "source-a";

fn verify(stored: &str, pin: &str) -> bool {
    stored == PIN_HASH && pin == PIN
}

fn never(_: &str, _: &str) -> bool {
    panic!("the PIN must not be checked here")
}

pub(crate) fn eng() -> Engine {
    Engine::new(vec![claude(), code_cli()], ISS, 365).unwrap()
}

fn params(client: &ClientConfig, redirect: &str) -> AuthorizeParams {
    AuthorizeParams {
        response_type: Some("code".into()),
        client_id: Some(client.client_id.clone()),
        redirect_uri: Some(redirect.into()),
        code_challenge: Some(secret::s256(VERIFIER)),
        code_challenge_method: Some("S256".into()),
        resource: Some(RES.into()),
        scope: Some("flynnos:read flynnos:write".into()),
        state: Some("xyz 1".into()),
    }
}

fn claude_params() -> AuthorizeParams {
    params(&claude(), &claude().redirect_uris[0])
}

fn query(url: &str, key: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| {
            let mut out = Vec::new();
            let b = v.as_bytes();
            let mut i = 0;
            while i < b.len() {
                if b[i] == b'%' {
                    out.push(
                        u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap(), 16)
                            .unwrap(),
                    );
                    i += 3;
                } else {
                    out.push(b[i]);
                    i += 1;
                }
            }
            String::from_utf8(out).unwrap()
        })
    })
}

fn approve(scopes: ScopeSet, label: &str) -> Decision {
    Decision::Approve {
        pin: PIN.into(),
        scopes,
        label: label.into(),
    }
}

fn wrong() -> Decision {
    Decision::Approve {
        pin: "wrong".into(),
        scopes: ScopeSet::full_agent(),
        label: "main".into(),
    }
}

/// Authorize and approve with the PIN; the redirect URL.
fn get_code(
    e: &Engine,
    st: &mut State,
    p: &AuthorizeParams,
    d: Decision,
    now: i64,
    r: &CounterRng,
) -> String {
    let c = e.check_authorize(p).unwrap();
    let o = e.open_consent(st, &c, SRC, now, r).unwrap();
    match e.confirm(
        st,
        Some(PIN_HASH),
        &o.id,
        &o.cookie,
        d,
        SRC,
        now,
        r,
        &verify,
    ) {
        Confirmed::Redirect {
            url,
            approved: true,
        } => url,
        other => panic!("{other:?}"),
    }
}

fn exchange(
    e: &Engine,
    st: &mut State,
    client: &ClientConfig,
    url: &str,
    now: i64,
    r: &CounterRng,
) -> Result<TokenOk, TokenError> {
    e.token(
        st,
        &TokenRequest {
            grant_type: Some("authorization_code".into()),
            code: query(url, "code"),
            redirect_uri: url.split_once('?').map(|x| x.0.to_string()),
            code_verifier: Some(VERIFIER.into()),
            client_id: Some(client.client_id.clone()),
            resource: Some(RES.into()),
            ..Default::default()
        },
        now,
        r,
    )
}

fn refresh(
    e: &Engine,
    st: &mut State,
    client: &ClientConfig,
    rt: &str,
    now: i64,
    r: &CounterRng,
) -> Result<TokenOk, TokenError> {
    e.token(
        st,
        &TokenRequest {
            grant_type: Some("refresh_token".into()),
            refresh_token: Some(rt.into()),
            client_id: Some(client.client_id.clone()),
            ..Default::default()
        },
        now,
        r,
    )
}

/// A connected Claude: (state, tokens).
fn connected(e: &Engine, r: &CounterRng) -> (State, TokenOk) {
    let mut st = State::default();
    let url = get_code(
        e,
        &mut st,
        &claude_params(),
        approve(ScopeSet::full_agent(), "main"),
        0,
        r,
    );
    let t = exchange(e, &mut st, &claude(), &url, 1, r).unwrap();
    (st, t)
}

/// A state with one of everything, for the store round-trip test.
pub(crate) fn full_state() -> State {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    refresh(&e, &mut st, &claude(), &t.refresh_token, 10, &r).unwrap();
    let c = e.check_authorize(&claude_params()).unwrap();
    e.open_consent(&mut st, &c, SRC, 20, &r).unwrap();
    let d = st.consents[0].display.clone();
    e.approve_local(&mut st, &d, None, Some("work".into()), 21)
        .unwrap();
    let url = get_code(
        &e,
        &mut st,
        &claude_params(),
        approve(ScopeSet::read_only(), "two"),
        22,
        &r,
    );
    assert!(url.contains("code="));
    st.pin_lock.failures = 1;
    st
}

#[test]
fn the_whole_flow() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let url = get_code(
        &e,
        &mut st,
        &claude_params(),
        approve(ScopeSet::full_agent(), "main"),
        0,
        &r,
    );
    assert!(url.starts_with("https://app.example/api/mcp/auth_callback?code=fos_ac_"));
    assert_eq!(query(&url, "state").as_deref(), Some("xyz 1"));
    assert_eq!(query(&url, "iss").as_deref(), Some(ISS));
    assert!(st.consents.is_empty());
    let t = exchange(&e, &mut st, &claude(), &url, 1, &r).unwrap();
    assert_eq!(t.event, "token.issued");
    assert_eq!(t.expires_in, 3600);
    assert_eq!(t.scope, "flynnos:read flynnos:write");
    let a = e.check_access(&st, &t.access_token, 2).unwrap();
    assert_eq!(a.agent, "remote-claude");
    assert_eq!(a.label, "main");
    assert_eq!(a.scopes, ScopeSet::full_agent());
    assert_eq!(st.grants[0].approved_by, "pin");
    // refresh
    let t2 = refresh(&e, &mut st, &claude(), &t.refresh_token, 100, &r).unwrap();
    assert_eq!(t2.event, "token.refreshed");
    assert_ne!(t2.refresh_token, t.refresh_token);
    assert!(e.check_access(&st, &t2.access_token, 101).is_some());
    assert!(
        e.check_access(&st, &t.access_token, 101).is_some(),
        "old access lives to its expiry"
    );
    assert!(
        e.check_access(&st, &t2.access_token, 100 + ACCESS_TTL_MS)
            .is_none()
    );
    // nothing secret is stored
    let text = st.to_json().to_string();
    for s in [
        &t.access_token,
        &t.refresh_token,
        &t2.access_token,
        &t2.refresh_token,
    ] {
        assert!(!text.contains(s.as_str()));
    }
}

#[test]
fn authorize_errors() {
    let e = eng();
    let mut p = claude_params();
    p.client_id = Some("https://unknown.example/c".into());
    assert!(matches!(
        e.check_authorize(&p),
        Err(AuthorizeError::Page(_))
    ));
    let mut p = claude_params();
    p.redirect_uri = Some("https://evil.example/cb".into());
    assert!(matches!(
        e.check_authorize(&p),
        Err(AuthorizeError::Page(_))
    ));
    let cases: [(EditParams, &str); 6] = [
        (
            &|p| p.code_challenge_method = Some("plain".into()),
            "invalid_request",
        ),
        (&|p| p.code_challenge_method = None, "invalid_request"),
        (
            &|p| p.code_challenge = Some("short".into()),
            "invalid_request",
        ),
        (
            &|p| p.resource = Some("https://other.example/mcp".into()),
            "invalid_target",
        ),
        (
            &|p| p.scope = Some("flynnos:read owner".into()),
            "invalid_scope",
        ),
        (
            &|p| p.response_type = Some("token".into()),
            "unsupported_response_type",
        ),
    ];
    for (f, want) in cases {
        let mut p = claude_params();
        f(&mut p);
        match e.check_authorize(&p) {
            Err(AuthorizeError::Redirect { url, error, .. }) => {
                assert_eq!(error, want);
                assert_eq!(query(&url, "state").as_deref(), Some("xyz 1"));
                assert_eq!(query(&url, "iss").as_deref(), Some(ISS));
            }
            other => panic!("{want}: {other:?}"),
        }
    }
    let mut p = claude_params();
    p.resource = None;
    assert!(matches!(
        e.check_authorize(&p),
        Err(AuthorizeError::Redirect {
            error: "invalid_target",
            ..
        })
    ));
    // no scope: the client's preselect
    let mut p = params(&code_cli(), "http://127.0.0.1:4242/callback");
    p.scope = None;
    assert_eq!(
        e.check_authorize(&p).unwrap().requested,
        ScopeSet::read_only()
    );
}

#[test]
fn disabled_client_is_unknown() {
    let mut c = code_cli();
    c.enabled = false;
    let e = Engine::new(vec![claude(), c.clone()], ISS, 365).unwrap();
    let p = params(&c, "http://localhost:5000/callback");
    assert!(matches!(
        e.check_authorize(&p),
        Err(AuthorizeError::Page(_))
    ));
}

#[test]
fn public_url_checks() {
    for bad in [
        "http://mcp.example",
        "https://",
        "https://mcp.example/x",
        "mcp.example",
    ] {
        assert!(Engine::new(vec![claude()], bad, 365).is_err(), "{bad}");
    }
    let e = Engine::new(vec![claude()], "https://mcp.example/", 365).unwrap();
    assert_eq!(e.issuer, ISS);
    assert_eq!(e.resource, RES);
}

#[test]
fn open_consents_are_capped_and_sources_limited() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    for i in 0..MAX_OPEN_CONSENTS {
        e.open_consent(&mut st, &c, &format!("s{i}"), 0, &r)
            .unwrap();
    }
    // full: asking again replaces only the asker's own request (FT-1515)
    let others = |st: &State| -> Vec<String> {
        let o = st.consents.iter().filter(|c| c.source != "s9");
        o.map(|c| c.id.clone()).collect()
    };
    let before = others(&st);
    let again = e.open_consent(&mut st, &c, "s9", 0, &r).unwrap();
    assert_eq!(st.consents.len(), MAX_OPEN_CONSENTS);
    assert_eq!(others(&st), before);
    let own: Vec<_> = st.consents.iter().filter(|c| c.source == "s9").collect();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].id, again.id);
    // full of requests the owner approved from the shell: refused, none lost
    for x in &mut st.consents {
        x.local_approval = Some((ScopeSet::read_only(), "main".into()));
    }
    let approved = st.consents.clone();
    assert!(matches!(
        e.open_consent(&mut st, &c, "s9", 0, &r),
        Err(AuthorizeError::Redirect {
            error: "temporarily_unavailable",
            ..
        })
    ));
    assert_eq!(st.consents, approved);
    // after they expire, one source may open 10 an hour, then it is blocked
    let mut st = State::default();
    let mut now = 0;
    for _ in 0..SOURCE_CONSENTS_PER_HOUR {
        e.open_consent(&mut st, &c, SRC, now, &r).unwrap();
        now += CONSENT_TTL_MS; // the previous one expired
    }
    assert_eq!(
        e.open_consent(&mut st, &c, SRC, now, &r).unwrap_err(),
        AuthorizeError::SourceBlocked
    );
    assert!(e.open_consent(&mut st, &c, "other", now, &r).is_ok());
    // blocked until unlock, not until the hour passes
    now += 10 * 60 * 60 * 1000;
    assert_eq!(
        e.open_consent(&mut st, &c, SRC, now, &r).unwrap_err(),
        AuthorizeError::SourceBlocked
    );
    e.unlock(&mut st);
    assert!(e.open_consent(&mut st, &c, SRC, now, &r).is_ok());
}

#[test]
fn strangers_with_three_open_requests_do_not_stop_a_fourth_source() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    for s in ["198.51.100.1", "198.51.100.2", "198.51.100.3"] {
        e.open_consent(&mut st, &c, s, 0, &r).unwrap();
    }
    let o = e.open_consent(&mut st, &c, "203.0.113.9", 0, &r).unwrap();
    assert!(e.consent_view(&st, &o.id, &o.cookie, 0).is_some());
    assert_eq!(st.consents.len(), 4);
}

#[test]
fn one_source_keeps_two_open_requests_and_a_third_replaces_its_oldest() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let other = e.open_consent(&mut st, &c, "other", 0, &r).unwrap();
    let a = e.open_consent(&mut st, &c, SRC, 1, &r).unwrap();
    let b = e.open_consent(&mut st, &c, SRC, 2, &r).unwrap();
    let d = e.open_consent(&mut st, &c, SRC, 3, &r).unwrap();
    assert!(e.consent_view(&st, &a.id, &a.cookie, 3).is_none());
    for o in [&other, &b, &d] {
        assert!(e.consent_view(&st, &o.id, &o.cookie, 3).is_some());
    }
}

#[test]
fn a_stranger_with_many_ipv6_networks_cannot_push_the_owner_out() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    // one /48, a new /64 for each request: every slot is taken
    let flood = |st: &mut State, from: usize| {
        for i in from..from + 2 * MAX_OPEN_CONSENTS {
            e.open_consent(st, &c, &format!("2001:db8:1:{i:x}::/64"), 0, &r)
                .unwrap();
            assert!(st.consents.len() <= MAX_OPEN_CONSENTS);
        }
    };
    flood(&mut st, 0);
    let owner = e.open_consent(&mut st, &c, "203.0.113.9", 0, &r).unwrap();
    flood(&mut st, 0x1000);
    assert_eq!(st.consents.len(), MAX_OPEN_CONSENTS);
    // the owner's page is still there and still works
    let got = e.confirm(
        &mut st,
        Some(PIN_HASH),
        &owner.id,
        &owner.cookie,
        approve(ScopeSet::full_agent(), "main"),
        "203.0.113.9",
        0,
        &r,
        &verify,
    );
    assert!(matches!(got, Confirmed::Redirect { approved: true, .. }));
}

#[test]
fn a_request_approved_from_the_shell_is_never_dropped_for_a_new_one() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    e.approve_local(&mut st, &o.display, None, None, 0).unwrap();
    // from its own source, then from more networks than there are slots
    for _ in 0..3 {
        e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    }
    for i in 0..2 * MAX_OPEN_CONSENTS {
        e.open_consent(&mut st, &c, &format!("s{i}"), 0, &r)
            .unwrap();
    }
    assert_eq!(st.consents.len(), MAX_OPEN_CONSENTS);
    assert!(e.consent_view(&st, &o.id, &o.cookie, 0).is_some());
}

#[test]
fn a_blocked_source_drops_nobody_when_all_slots_are_taken() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    for i in 0..MAX_OPEN_CONSENTS {
        e.open_consent(&mut st, &c, &format!("s{i}"), 0, &r)
            .unwrap();
    }
    st.sources.push(crate::state::Source {
        addr: "bad".into(),
        blocked: true,
        ..Default::default()
    });
    let before = st.consents.clone();
    assert_eq!(
        e.open_consent(&mut st, &c, "bad", 0, &r).unwrap_err(),
        AuthorizeError::SourceBlocked
    );
    assert_eq!(st.consents, before);
}

#[test]
fn a_flood_cannot_drop_a_request_while_its_pin_is_checked() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let owner = "203.0.113.7";
    let first = e.open_consent(&mut st, &c, owner, 0, &r).unwrap();
    let second = e.open_consent(&mut st, &c, owner, 0, &r).unwrap();
    let begun = e.begin_confirm(
        &mut st,
        true,
        &first.id,
        &first.cookie,
        &approve(ScopeSet::read_only(), "main"),
        owner,
        1,
        &r,
    );
    let Begin::VerifyPin { scopes, label } = begun else {
        panic!("{begun:?}")
    };
    // 32 other addresses open two each while the check runs
    for n in 0..32 {
        let src = format!("192.0.2.{n}");
        e.open_consent(&mut st, &c, &src, 2, &r).unwrap();
        e.open_consent(&mut st, &c, &src, 2, &r).unwrap();
    }
    // the tried one has a place of its own, and does not make the owner's
    // address look busy, so the second request stays too
    assert_eq!(st.consents.len(), MAX_OPEN_CONSENTS + 1);
    assert!(st.consents.iter().any(|c| c.id == second.id));
    let got = e.finish_confirm(&mut st, &first.id, scopes, label, true, owner, 3, &r);
    assert!(
        matches!(got, Confirmed::Redirect { approved: true, .. }),
        "{got:?}"
    );
}

#[test]
fn tried_requests_take_no_room_from_the_owners_untried_one() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    // two addresses, two wrong PINs each: under both the lock and the block
    for src in ["192.0.2.1", "192.0.2.2"] {
        for _ in 0..2 {
            let o = e.open_consent(&mut st, &c, src, 0, &r).unwrap();
            let got = e.confirm(
                &mut st,
                Some(PIN_HASH),
                &o.id,
                &o.cookie,
                wrong(),
                src,
                0,
                &r,
                &verify,
            );
            assert!(matches!(got, Confirmed::Retry { .. }), "{got:?}");
        }
    }
    let owner = e.open_consent(&mut st, &c, "203.0.113.7", 1, &r).unwrap();
    let open = |st: &State| st.consents.iter().any(|c| c.id == owner.id);
    // as many newcomers as it outlasted before tried requests were kept
    for n in 0..63 {
        e.open_consent(&mut st, &c, &format!("198.51.100.{n}"), 2, &r)
            .unwrap();
    }
    assert!(open(&st));
    assert_eq!(st.consents.len(), MAX_OPEN_CONSENTS + 4);
    e.open_consent(&mut st, &c, "198.51.100.200", 2, &r)
        .unwrap();
    assert!(!open(&st));
    assert_eq!(st.consents.len(), MAX_OPEN_CONSENTS + 4);
}

#[test]
fn wrong_pins_lock_and_only_unlock_opens() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let mut now = 0;
    // 5 wrong PINs from different sources and requests
    for i in 0..PIN_FAILURES_TO_LOCK {
        let src = format!("s{i}");
        let o = e.open_consent(&mut st, &c, &src, now, &r).unwrap();
        let got = e.confirm(
            &mut st,
            Some(PIN_HASH),
            &o.id,
            &o.cookie,
            wrong(),
            &src,
            now,
            &r,
            &verify,
        );
        if i + 1 < PIN_FAILURES_TO_LOCK {
            assert_eq!(
                got,
                Confirmed::Retry {
                    message: "wrong PIN".into(),
                    wrong_pin: true
                }
            );
        } else {
            assert_eq!(got, Confirmed::Locked);
        }
        now += CONSENT_TTL_MS;
    }
    assert!(st.pin_lock.locked);
    // locked: even the right PIN is refused, and no Argon2 runs
    let o = e.open_consent(&mut st, &c, "s9", now, &r).unwrap();
    let d = approve(ScopeSet::full_agent(), "main");
    assert_eq!(
        e.confirm(
            &mut st,
            Some(PIN_HASH),
            &o.id,
            &o.cookie,
            d.clone(),
            "s9",
            now,
            &r,
            &never
        ),
        Confirmed::Locked
    );
    // no timed unlock
    now += 365 * DAY_MS;
    let o = e.open_consent(&mut st, &c, "s9", now, &r).unwrap();
    assert_eq!(
        e.confirm(
            &mut st,
            Some(PIN_HASH),
            &o.id,
            &o.cookie,
            d.clone(),
            "s9",
            now,
            &r,
            &never
        ),
        Confirmed::Locked
    );
    e.unlock(&mut st);
    assert!(matches!(
        e.confirm(
            &mut st,
            Some(PIN_HASH),
            &o.id,
            &o.cookie,
            d,
            "s9",
            now,
            &r,
            &verify
        ),
        Confirmed::Redirect { approved: true, .. }
    ));
    assert_eq!(st.pin_lock.failures, 0);
}

#[test]
fn tries_are_counted_before_the_check() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    let d = wrong();
    // many parallel tries begin before any finishes: only 5 get to check
    let mut checks = 0;
    for _ in 0..20 {
        if let Begin::VerifyPin { .. } = e.begin_confirm(
            &mut st,
            true,
            &o.id,
            &o.cookie,
            &d,
            &format!("s{checks}"),
            0,
            &r,
        ) {
            checks += 1;
        }
    }
    assert_eq!(checks, PIN_FAILURES_TO_LOCK);
    assert!(st.pin_lock.locked);
}

#[test]
fn a_source_with_three_wrong_pins_is_blocked() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    for _ in 0..SOURCE_WRONG_PINS_TO_BLOCK - 1 {
        assert!(matches!(
            e.confirm(
                &mut st,
                Some(PIN_HASH),
                &o.id,
                &o.cookie,
                wrong(),
                SRC,
                0,
                &r,
                &verify
            ),
            Confirmed::Retry {
                wrong_pin: true,
                ..
            }
        ));
    }
    match e.confirm(
        &mut st,
        Some(PIN_HASH),
        &o.id,
        &o.cookie,
        wrong(),
        SRC,
        0,
        &r,
        &verify,
    ) {
        Confirmed::Redirect {
            url,
            approved: false,
        } => assert_eq!(query(&url, "error").as_deref(), Some("access_denied")),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        e.open_consent(&mut st, &c, SRC, 1, &r).unwrap_err(),
        AuthorizeError::SourceBlocked
    );
    assert!(!st.pin_lock.locked, "the global lock is separate");
}

#[test]
fn deny_cookie_expiry_and_choices() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    let v = e.consent_view(&st, &o.id, &o.cookie, 0).unwrap();
    assert_eq!(v.client_name, "Claude");
    assert_eq!(v.redirect_host, "app.example");
    assert_eq!(v.preselect, ScopeSet::full_agent());
    assert_eq!(v.display, o.display);
    assert!(e.consent_view(&st, &o.id, "fos_ck_other", 0).is_none());
    let d = approve(ScopeSet::full_agent(), "main");
    assert_eq!(
        e.confirm(
            &mut st,
            Some(PIN_HASH),
            &o.id,
            "fos_ck_other",
            d.clone(),
            SRC,
            0,
            &r,
            &never
        ),
        Confirmed::Gone
    );
    // a scope beyond the client's maximum, a bad label, a write without read
    let mut narrow = code_cli();
    narrow.scopes = ScopeSet::read_only();
    narrow.preselect = ScopeSet::read_only();
    let e2 = Engine::new(vec![claude(), narrow.clone()], ISS, 365).unwrap();
    let c2 = e2
        .check_authorize(&params(&narrow, "http://localhost:9/callback"))
        .unwrap();
    let o2 = e2.open_consent(&mut st, &c2, SRC, 0, &r).unwrap();
    for bad in [
        approve(ScopeSet::full_agent(), "main"),
        approve(ScopeSet::read_only(), "Bad Label"),
        approve(ScopeSet::new(), "main"),
    ] {
        assert!(matches!(
            e2.confirm(
                &mut st,
                Some(PIN_HASH),
                &o2.id,
                &o2.cookie,
                bad,
                SRC,
                0,
                &r,
                &never
            ),
            Confirmed::Retry {
                wrong_pin: false,
                ..
            }
        ));
    }
    assert_eq!(st.pin_lock.failures, 0, "refused before the PIN counts");
    // deny
    match e.confirm(
        &mut st,
        Some(PIN_HASH),
        &o.id,
        &o.cookie,
        Decision::Deny,
        SRC,
        0,
        &r,
        &never,
    ) {
        Confirmed::Redirect {
            url,
            approved: false,
        } => {
            assert_eq!(query(&url, "error").as_deref(), Some("access_denied"));
            assert_eq!(query(&url, "state").as_deref(), Some("xyz 1"));
        }
        other => panic!("{other:?}"),
    }
    // expiry
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    assert_eq!(
        e.confirm(
            &mut st,
            Some(PIN_HASH),
            &o.id,
            &o.cookie,
            d,
            SRC,
            CONSENT_TTL_MS,
            &r,
            &never
        ),
        Confirmed::Gone
    );
}

#[test]
fn no_pin_and_the_local_path() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    let d = approve(ScopeSet::full_agent(), "main");
    match e.confirm(
        &mut st,
        None,
        &o.id,
        &o.cookie,
        d.clone(),
        SRC,
        0,
        &r,
        &never,
    ) {
        Confirmed::Retry { message, .. } => assert!(message.contains(&o.display)),
        other => panic!("{other:?}"),
    }
    assert!(e.approve_local(&mut st, "ZZZ-ZZZ", None, None, 0).is_err());
    assert!(
        e.approve_local(
            &mut st,
            &o.display,
            Some(ScopeSet::parse("flynnos:write").unwrap()),
            None,
            0
        )
        .is_err()
    );
    assert!(
        e.approve_local(&mut st, &o.display, None, Some("Bad".into()), 0)
            .is_err()
    );
    let (sc, lb) = e
        .approve_local(&mut st, &o.display.to_lowercase(), None, None, 0)
        .unwrap();
    assert_eq!((sc, lb.as_str()), (ScopeSet::full_agent(), "main"));
    assert!(
        e.consent_view(&st, &o.id, &o.cookie, 0)
            .unwrap()
            .locally_approved
    );
    // the code goes to the page that opened the request, with no PIN
    let url = match e.confirm(&mut st, None, &o.id, &o.cookie, d, SRC, 1, &r, &never) {
        Confirmed::Redirect {
            url,
            approved: true,
        } => url,
        other => panic!("{other:?}"),
    };
    let t = exchange(&e, &mut st, &claude(), &url, 2, &r).unwrap();
    assert_eq!(st.grants[0].approved_by, "local");
    assert!(e.check_access(&st, &t.access_token, 3).is_some());
}

#[test]
fn code_rules() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let d = || approve(ScopeSet::full_agent(), "main");
    // reuse revokes the grant it made
    let url = get_code(&e, &mut st, &claude_params(), d(), 0, &r);
    let t = exchange(&e, &mut st, &claude(), &url, 1, &r).unwrap();
    let err = exchange(&e, &mut st, &claude(), &url, 2, &r).unwrap_err();
    assert_eq!(err.error, "invalid_grant");
    assert_eq!(err.revoked_grant.as_deref(), Some(t.grant_id.as_str()));
    assert!(e.check_access(&st, &t.access_token, 3).is_none());
    // a wrong verifier burns the code
    let url = get_code(&e, &mut st, &claude_params(), d(), 10, &r);
    let mut req = TokenRequest {
        grant_type: Some("authorization_code".into()),
        code: query(&url, "code"),
        redirect_uri: Some(claude().redirect_uris[0].clone()),
        code_verifier: Some("x".repeat(43)),
        client_id: Some(claude().client_id),
        ..Default::default()
    };
    assert_eq!(
        e.token(&mut st, &req, 11, &r).unwrap_err().error,
        "invalid_grant"
    );
    req.code_verifier = Some(VERIFIER.into());
    assert_eq!(
        e.token(&mut st, &req, 11, &r).unwrap_err().error,
        "invalid_grant"
    );
    // wrong redirect, other client, wrong resource, expired
    let checks: [(EditToken, &str, i64); 6] = [
        (
            &|q| q.redirect_uri = Some("https://app.example/other".into()),
            "invalid_grant",
            21,
        ),
        (&|q| q.redirect_uri = None, "invalid_grant", 21),
        (
            &|q| q.client_id = Some(code_cli().client_id),
            "invalid_grant",
            21,
        ),
        (
            &|q| q.resource = Some("https://other.example/mcp".into()),
            "invalid_target",
            21,
        ),
        (&|q| q.resource = None, "invalid_target", 21),
        (&|_| (), "invalid_grant", 20 + CODE_TTL_MS),
    ];
    for (f, want, at) in checks {
        let url = get_code(&e, &mut st, &claude_params(), d(), 20, &r);
        let mut q = TokenRequest {
            grant_type: Some("authorization_code".into()),
            code: query(&url, "code"),
            redirect_uri: Some(claude().redirect_uris[0].clone()),
            code_verifier: Some(VERIFIER.into()),
            client_id: Some(claude().client_id),
            resource: Some(RES.into()),
            ..Default::default()
        };
        f(&mut q);
        assert_eq!(e.token(&mut st, &q, at, &r).unwrap_err().error, want);
        st.consents.clear();
    }
    // unknown grant type and client
    let q = TokenRequest {
        grant_type: Some("password".into()),
        ..Default::default()
    };
    assert_eq!(
        e.token(&mut st, &q, 30, &r).unwrap_err().error,
        "unsupported_grant_type"
    );
    let q = TokenRequest {
        grant_type: Some("authorization_code".into()),
        client_id: Some("https://nobody.example/".into()),
        code: Some("fos_ac_x".into()),
        ..Default::default()
    };
    assert_eq!(
        e.token(&mut st, &q, 30, &r).unwrap_err().error,
        "invalid_client"
    );
}

#[test]
fn refresh_grace_three_reuses_in_thirty_seconds() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    let t1 = refresh(&e, &mut st, &claude(), &t.refresh_token, 1000, &r).unwrap();
    // the response was lost: the client retries with the old token
    let mut last = t1.clone();
    for i in 0..REFRESH_GRACE_REUSES {
        let g = refresh(
            &e,
            &mut st,
            &claude(),
            &t.refresh_token,
            1000 + 5000 * i64::from(i + 1),
            &r,
        )
        .unwrap();
        assert_eq!(g.event, "refresh.grace");
        // the pair issued before it is dead, the new one lives
        assert!(e.check_access(&st, &last.access_token, 20_000).is_none());
        assert_eq!(
            refresh(
                &e,
                &mut st.clone(),
                &claude(),
                &last.refresh_token,
                20_000,
                &r
            )
            .unwrap_err()
            .error,
            "invalid_grant"
        );
        assert!(e.check_access(&st, &g.access_token, 20_000).is_some());
        last = g;
    }
    // a 4th reuse revokes the grant
    let err = refresh(&e, &mut st, &claude(), &t.refresh_token, 20_000, &r).unwrap_err();
    assert!(err.revoked_grant.is_some());
    assert!(e.check_access(&st, &last.access_token, 20_001).is_none());
    assert_eq!(
        refresh(&e, &mut st, &claude(), &last.refresh_token, 20_002, &r)
            .unwrap_err()
            .error,
        "invalid_grant"
    );
}

#[test]
fn a_token_superseded_in_the_grace_revokes_the_grant() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    // the client rotates; a thief who stole the old token uses it in the grace
    let legit = refresh(&e, &mut st, &claude(), &t.refresh_token, 1000, &r).unwrap();
    let thief = refresh(&e, &mut st, &claude(), &t.refresh_token, 2000, &r).unwrap();
    assert_eq!(thief.event, "refresh.grace");
    // the client's next refresh uses its (now superseded) token: the grant
    // dies, so the thief keeps nothing
    let err = refresh(&e, &mut st, &claude(), &legit.refresh_token, 3000, &r).unwrap_err();
    assert_eq!(err.revoked_grant.as_deref(), Some(t.grant_id.as_str()));
    assert!(e.check_access(&st, &thief.access_token, 3001).is_none());
    assert_eq!(
        refresh(&e, &mut st, &claude(), &thief.refresh_token, 3002, &r)
            .unwrap_err()
            .error,
        "invalid_grant"
    );
}

#[test]
fn a_reused_token_revokes_whatever_else_the_request_says() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    refresh(&e, &mut st, &claude(), &t.refresh_token, 1000, &r).unwrap();
    // out of the grace, with a wrong client and a bad scope: still revoked
    let q = TokenRequest {
        grant_type: Some("refresh_token".into()),
        refresh_token: Some(t.refresh_token.clone()),
        client_id: Some("https://nobody.example/".into()),
        scope: Some("owner".into()),
        ..Default::default()
    };
    let err = e
        .token(&mut st, &q, 1000 + REFRESH_GRACE_MS + 1, &r)
        .unwrap_err();
    assert_eq!(err.revoked_grant.as_deref(), Some(t.grant_id.as_str()));
    assert!(!st.grants[0].live());
}

#[test]
fn access_tokens_per_grant_are_bounded() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    let mut rt = t.refresh_token;
    for i in 0..20 {
        rt = refresh(&e, &mut st, &claude(), &rt, 10 + i, &r)
            .unwrap()
            .refresh_token;
    }
    assert_eq!(st.grants[0].access.len(), ACCESS_KEEP);
}

#[test]
fn debug_never_shows_a_secret() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    assert!(!format!("{o:?}").contains(&o.cookie));
    let d = approve(ScopeSet::full_agent(), "main");
    assert!(!format!("{d:?}").contains(PIN));
    let conf = e.confirm(
        &mut st,
        Some(PIN_HASH),
        &o.id,
        &o.cookie,
        d,
        SRC,
        0,
        &r,
        &verify,
    );
    let Confirmed::Redirect { url, .. } = &conf else {
        panic!("{conf:?}")
    };
    let code = query(url, "code").unwrap();
    assert!(!format!("{conf:?}").contains(&code));
    let q = TokenRequest {
        grant_type: Some("authorization_code".into()),
        code: Some(code.clone()),
        redirect_uri: Some(claude().redirect_uris[0].clone()),
        code_verifier: Some(VERIFIER.into()),
        client_id: Some(claude().client_id),
        resource: Some(RES.into()),
        refresh_token: Some("fos_rt_secret".into()),
        ..Default::default()
    };
    let dq = format!("{q:?}");
    for s in [code.as_str(), VERIFIER, "fos_rt_secret"] {
        assert!(!dq.contains(s), "{dq}");
    }
    let t = e.token(&mut st, &q, 1, &r).unwrap();
    let dt = format!("{t:?}");
    assert!(
        !dt.contains(&t.access_token) && !dt.contains(&t.refresh_token),
        "{dt}"
    );
    let a = e.check_access(&st, &t.access_token, 2).unwrap();
    assert_eq!(a.token_prefix.len(), 8);
    assert!(!format!("{a:?}").contains(&secret::hash(&t.access_token)));
}

#[test]
fn scope_parameter_is_capped_and_not_echoed() {
    let e = eng();
    let mut p = claude_params();
    p.scope = Some("x".repeat(MAX_SCOPE_PARAM + 1));
    assert!(matches!(
        e.check_authorize(&p),
        Err(AuthorizeError::Redirect {
            error: "invalid_scope",
            ..
        })
    ));
    p.scope = Some("<script>".into());
    match e.check_authorize(&p) {
        Err(AuthorizeError::Redirect {
            url, description, ..
        }) => {
            assert!(!url.contains("%3Cscript") && !description.contains("<script"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_client_narrowed_during_the_pin_check_gets_no_code() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    let d = approve(ScopeSet::full_agent(), "main");
    let Begin::VerifyPin { scopes, label } =
        e.begin_confirm(&mut st, true, &o.id, &o.cookie, &d, SRC, 0, &r)
    else {
        panic!()
    };
    let mut narrowed = claude();
    narrowed.scopes = ScopeSet::read_only();
    narrowed.preselect = ScopeSet::read_only();
    let e2 = Engine::new(vec![narrowed], ISS, 365).unwrap();
    assert!(matches!(
        e2.finish_confirm(&mut st, &o.id, scopes, label, true, SRC, 1, &r),
        Confirmed::Redirect {
            approved: false,
            ..
        }
    ));
}

#[test]
fn source_tries_are_counted_before_the_check() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let c = e.check_authorize(&claude_params()).unwrap();
    let o = e.open_consent(&mut st, &c, SRC, 0, &r).unwrap();
    let d = wrong();
    let mut checks = 0;
    for _ in 0..10 {
        if let Begin::VerifyPin { .. } =
            e.begin_confirm(&mut st, true, &o.id, &o.cookie, &d, SRC, 0, &r)
        {
            checks += 1;
        }
    }
    assert_eq!(checks, SOURCE_WRONG_PINS_TO_BLOCK);
}

#[test]
fn sources_are_bounded_and_blocked_ones_kept() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    st.sources.push(crate::state::Source {
        addr: "bad".into(),
        blocked: true,
        ..Default::default()
    });
    let c = e.check_authorize(&claude_params()).unwrap();
    for i in 0..(MAX_SOURCES + 50) {
        let _ = e.open_consent(&mut st, &c, &format!("s{i}"), i as i64, &r);
        st.consents.clear();
    }
    assert!(st.sources.len() <= MAX_SOURCES);
    assert!(st.sources.iter().any(|s| s.addr == "bad" && s.blocked));
}

#[test]
fn refresh_reuse_after_the_grace_or_of_an_older_token_revokes() {
    let e = eng();
    let r = CounterRng::default();
    // after 30 s
    let (mut st, t) = connected(&e, &r);
    let t1 = refresh(&e, &mut st, &claude(), &t.refresh_token, 1000, &r).unwrap();
    let err = refresh(
        &e,
        &mut st,
        &claude(),
        &t.refresh_token,
        1000 + REFRESH_GRACE_MS + 1,
        &r,
    )
    .unwrap_err();
    assert!(err.revoked_grant.is_some());
    assert!(e.check_access(&st, &t1.access_token, 40_000).is_none());
    // an older (retired) token
    let (mut st, t) = connected(&e, &r);
    let t1 = refresh(&e, &mut st, &claude(), &t.refresh_token, 1000, &r).unwrap();
    let t2 = refresh(&e, &mut st, &claude(), &t1.refresh_token, 2000, &r).unwrap();
    let err = refresh(&e, &mut st, &claude(), &t.refresh_token, 2001, &r).unwrap_err();
    assert!(err.revoked_grant.is_some());
    assert!(e.check_access(&st, &t2.access_token, 2002).is_none());
    // a clock that went back is not a grace
    let (mut st, t) = connected(&e, &r);
    refresh(&e, &mut st, &claude(), &t.refresh_token, 100_000, &r).unwrap();
    assert!(
        refresh(&e, &mut st, &claude(), &t.refresh_token, 99_000, &r)
            .unwrap_err()
            .revoked_grant
            .is_some()
    );
}

#[test]
fn refresh_scope_and_resource() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    let mut q = TokenRequest {
        grant_type: Some("refresh_token".into()),
        refresh_token: Some(t.refresh_token.clone()),
        client_id: Some(claude().client_id),
        resource: Some("https://other.example/mcp".into()),
        ..Default::default()
    };
    assert_eq!(
        e.token(&mut st, &q, 5, &r).unwrap_err().error,
        "invalid_target"
    );
    q.resource = Some(RES.into());
    q.scope = Some("flynnos:read".into());
    let n = e.token(&mut st, &q, 5, &r).unwrap();
    assert_eq!(n.scope, "flynnos:read");
    assert_eq!(
        e.check_access(&st, &n.access_token, 6).unwrap().scopes,
        ScopeSet::read_only()
    );
    // another client cannot use it
    q.refresh_token = Some(n.refresh_token.clone());
    q.client_id = Some(code_cli().client_id);
    q.scope = None;
    assert_eq!(
        e.token(&mut st, &q, 7, &r).unwrap_err().error,
        "invalid_grant"
    );
}

#[test]
fn labels_make_separate_grants_and_same_label_replaces() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, main) = connected(&e, &r);
    let url = get_code(
        &e,
        &mut st,
        &claude_params(),
        approve(ScopeSet::full_agent(), "work"),
        10,
        &r,
    );
    let work = exchange(&e, &mut st, &claude(), &url, 11, &r).unwrap();
    assert_eq!(work.replaced, None);
    assert_eq!(
        e.check_access(&st, &work.access_token, 12).unwrap().agent,
        "remote-claude.work"
    );
    assert!(e.check_access(&st, &main.access_token, 12).is_some());
    let url = get_code(
        &e,
        &mut st,
        &claude_params(),
        approve(ScopeSet::read_only(), "main"),
        20,
        &r,
    );
    let main2 = exchange(&e, &mut st, &claude(), &url, 21, &r).unwrap();
    assert_eq!(main2.replaced.as_deref(), Some(main.grant_id.as_str()));
    assert!(e.check_access(&st, &main.access_token, 22).is_none());
    assert_eq!(
        refresh(&e, &mut st, &claude(), &main.refresh_token, 22, &r)
            .unwrap_err()
            .error,
        "invalid_grant"
    );
    assert_eq!(
        e.check_access(&st, &main2.access_token, 22).unwrap().scopes,
        ScopeSet::read_only()
    );
    assert!(e.check_access(&st, &work.access_token, 22).is_some());
}

#[test]
fn effective_scopes_follow_the_client_config() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    let mut narrowed = claude();
    narrowed.scopes = ScopeSet::read_only();
    narrowed.preselect = ScopeSet::read_only();
    let e2 = Engine::new(vec![narrowed, code_cli()], ISS, 365).unwrap();
    assert_eq!(
        e2.check_access(&st, &t.access_token, 2).unwrap().scopes,
        ScopeSet::read_only()
    );
    let n = refresh(&e2, &mut st, &claude(), &t.refresh_token, 3, &r).unwrap();
    assert_eq!(n.scope, "flynnos:read");
    // disabled: refused on /mcp and /token
    let mut off = claude();
    off.enabled = false;
    let e3 = Engine::new(vec![off, code_cli()], ISS, 365).unwrap();
    assert!(e3.check_access(&st, &n.access_token, 4).is_none());
    assert_eq!(
        refresh(&e3, &mut st, &claude(), &n.refresh_token, 4, &r)
            .unwrap_err()
            .error,
        "invalid_client"
    );
    // removed
    let e4 = Engine::new(vec![code_cli()], ISS, 365).unwrap();
    assert!(e4.check_access(&st, &n.access_token, 4).is_none());
}

#[test]
fn idle_and_absolute_lifetimes() {
    let r = CounterRng::default();
    // idle: 30 days with no refresh
    let e = eng();
    let (mut st, t) = connected(&e, &r);
    assert_eq!(
        refresh(
            &e,
            &mut st,
            &claude(),
            &t.refresh_token,
            1 + REFRESH_TTL_MS,
            &r
        )
        .unwrap_err()
        .error,
        "invalid_grant"
    );
    // used every 20 days, it lives until the absolute end
    let e = Engine::new(vec![claude()], ISS, 60).unwrap();
    let (mut st, t) = connected(&e, &r);
    let mut rt = t.refresh_token;
    let mut now = 1;
    let mut last_access = String::new();
    loop {
        now += 20 * DAY_MS;
        match refresh(&e, &mut st, &claude(), &rt, now, &r) {
            Ok(n) => {
                rt = n.refresh_token;
                last_access = n.access_token;
            }
            Err(err) => {
                assert_eq!(err.error, "invalid_grant");
                break;
            }
        }
    }
    assert!(now > 60 * DAY_MS && now <= 81 * DAY_MS, "{now}");
    assert!(e.check_access(&st, &last_access, 60 * DAY_MS + 1).is_none());
    // 0 = no absolute limit
    let e = Engine::new(vec![claude()], ISS, 0).unwrap();
    let (st, _) = connected(&e, &r);
    assert_eq!(st.grants[0].ends, i64::MAX);
}

#[test]
fn revocation() {
    let e = eng();
    let r = CounterRng::default();
    let (mut st, t) = connected(&e, &r);
    assert_eq!(
        e.revoke_token(&mut st, &t.access_token, 2).as_deref(),
        Some(t.grant_id.as_str())
    );
    assert!(e.check_access(&st, &t.access_token, 3).is_none());
    let n = refresh(&e, &mut st, &claude(), &t.refresh_token, 4, &r).unwrap();
    assert!(e.check_access(&st, &n.access_token, 5).is_some());
    assert!(e.revoke_token(&mut st, "fos_rt_unknown", 5).is_none());
    assert!(e.revoke_token(&mut st, "garbage", 5).is_none());
    assert!(e.revoke_token(&mut st, &n.refresh_token, 6).is_some());
    assert!(e.check_access(&st, &n.access_token, 7).is_none());
    assert!(!st.grants[0].live());
    // from the shell
    let (mut st, t) = connected(&e, &r);
    assert!(e.revoke_grant(&mut st, &t.grant_id, "owner", 2));
    assert!(!e.revoke_grant(&mut st, &t.grant_id, "owner", 3));
    assert!(e.check_access(&st, &t.access_token, 3).is_none());
    // revoked grants are dropped after a while
    e.prune(&mut st, 2 + REVOKED_KEEP_MS);
    assert!(st.grants.is_empty());
}

#[test]
fn loopback_client_flow() {
    let e = eng();
    let r = CounterRng::default();
    let mut st = State::default();
    let p = params(&code_cli(), "http://127.0.0.1:53111/callback");
    let url = get_code(
        &e,
        &mut st,
        &p,
        approve(ScopeSet::read_only(), "main"),
        0,
        &r,
    );
    assert!(url.starts_with("http://127.0.0.1:53111/callback?code="));
    let t = exchange(&e, &mut st, &code_cli(), &url, 1, &r).unwrap();
    let a = e.check_access(&st, &t.access_token, 2).unwrap();
    assert_eq!(a.agent, "remote-claude-code");
    assert_eq!(a.scopes, ScopeSet::read_only());
}

#[test]
fn state_json_round_trip() {
    let st = full_state();
    let back = State::from_json(&st.to_json()).unwrap();
    assert_eq!(back, st);
}
