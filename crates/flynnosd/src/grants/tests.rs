use super::*;
use crate::config::Config;
use crate::store::testutil::tmpdir;
use flynnos_auth::engine::{AuthorizeParams, Decision, TokenRequest};
use flynnos_auth::{CounterRng, secret};
use flynnos_platform::paths::Dirs;

const CONFIG: &str = r#"
[remote]
public_url = "https://mcp.example"

[[remote.client]]
client_id = "https://client.example/oauth/metadata.json"
name = "Claude"
agent = "claude"
redirect_uris = ["https://app.example/api/mcp/auth_callback"]
scopes = ["flynnos:read", "flynnos:write"]
"#;

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

fn ctx(name: &str) -> Ctx {
    let base = tmpdir(name);
    let data = base.join("data");
    std::fs::create_dir_all(&data).unwrap();
    Ctx {
        dirs: Dirs {
            data,
            config: base.join("config"),
            log: base.join("log"),
        },
        config_file: base.join("config/flynnosd.toml"),
        config: Config::parse(CONFIG).unwrap(),
        data_explicit: true,
    }
}

fn run(ctx: &Ctx, g: Grants, input: &str, now: i64) -> (Result<u8, String>, String) {
    let mut inp = input.as_bytes();
    let mut out = Vec::new();
    let r = run_with(
        ctx,
        &g,
        &mut Io {
            input: &mut inp,
            out: &mut out,
            tty: false,
        },
        now,
    );
    (r, String::from_utf8(out).unwrap())
}

fn dir(ctx: &Ctx) -> AuthDir {
    AuthDir::open(ctx.dirs.data.join(AUTH_DIR)).unwrap()
}

/// Open a consent page as the router would; (id, display, cookie).
fn open(ctx: &Ctx, now: i64) -> (String, String, String) {
    let e = ctx.config.remote.as_ref().unwrap().engine().unwrap();
    let p = AuthorizeParams {
        response_type: Some("code".into()),
        client_id: Some("https://client.example/oauth/metadata.json".into()),
        redirect_uri: Some("https://app.example/api/mcp/auth_callback".into()),
        code_challenge: Some(secret::s256(VERIFIER)),
        code_challenge_method: Some("S256".into()),
        resource: Some("https://mcp.example/mcp".into()),
        scope: None,
        state: None,
    };
    let c = e.check_authorize(&p).unwrap();
    let (o, _) = dir(ctx)
        .update(|s| {
            e.open_consent(s, &c, "source-a", now, &CounterRng::default())
                .unwrap()
        })
        .unwrap();
    (o.id, o.display, o.cookie)
}

#[test]
fn set_pin_then_unlock() {
    let c = ctx("grants-pin");
    let (r, _) = run(&c, Grants::SetPin, "short\nshort\n", 0);
    assert!(r.unwrap_err().contains("at least"));
    let (r, _) = run(&c, Grants::SetPin, "correct horse\ncorrect horsf\n", 0);
    assert!(r.unwrap_err().contains("differ"));
    assert_eq!(dir(&c).pin().unwrap(), None);
    dir(&c).update(|s| s.pin_lock.locked = true).unwrap();
    let (r, out) = run(&c, Grants::SetPin, "correct horse\ncorrect horse\n", 0);
    assert_eq!(r, Ok(0), "{out}");
    let h = dir(&c).pin().unwrap().unwrap();
    assert!(pin::verify(&h, "correct horse"));
    assert!(!out.contains("correct horse"), "the PIN is never printed");
    assert!(
        !dir(&c).read().unwrap().pin_lock.locked,
        "set-pin clears the lock"
    );
    let (_, out) = run(&c, Grants::SetPin, "12345678\n12345678\n", 0);
    assert!(out.contains("note:"), "{out}");
    dir(&c)
        .update(|s| {
            s.pin_lock.locked = true;
            s.pin_lock.failures = 5;
        })
        .unwrap();
    let (_, out) = run(&c, Grants::List, "", 0);
    assert!(out.contains("LOCKED"));
    assert_eq!(run(&c, Grants::Unlock, "", 0).0, Ok(0));
    assert_eq!(dir(&c).read().unwrap().pin_lock, Default::default());
}

#[test]
fn pending_and_local_approve_then_list_and_revoke() {
    let c = ctx("grants-approve");
    let (_, out) = run(&c, Grants::Pending, "", 0);
    assert!(out.contains("no consent pages"));
    let (id, display, cookie) = open(&c, 1000);
    let (_, out) = run(&c, Grants::Pending, "", 2000);
    assert!(
        out.contains(&display) && out.contains("source-a") && out.contains("Claude"),
        "{out}"
    );
    let approve = |label: Option<&str>| Grants::Approve {
        display: display.to_lowercase(),
        scopes: None,
        label: label.map(str::to_string),
    };
    // saying no changes nothing
    let (r, out) = run(&c, approve(None), "n\n", 2000);
    assert_eq!(r, Ok(1));
    assert!(
        out.contains("source-a") && out.contains("app.example"),
        "{out}"
    );
    assert!(dir(&c).read().unwrap().consents[0].local_approval.is_none());
    // unknown id, bad label
    let mut bad = approve(None);
    if let Grants::Approve { display, .. } = &mut bad {
        *display = "ZZZ-ZZZ".into();
    }
    assert!(run(&c, bad, "y\n", 2000).0.is_err());
    assert!(run(&c, approve(Some("Bad Label")), "y\n", 2000).0.is_err());
    let (r, out) = run(&c, approve(Some("work")), "y\n", 2000);
    assert_eq!(r, Ok(0), "{out}");
    // the page then finishes, the client exchanges the code
    let e = c.config.remote.as_ref().unwrap().engine().unwrap();
    let rng = CounterRng::default();
    dir(&c)
        .update(|s| {
            let conf = e.confirm(
                s,
                None,
                &id,
                &cookie,
                Decision::Deny,
                "source-a",
                3000,
                &rng,
                &|_, _| false,
            );
            // Deny still wins over a local approval
            assert!(matches!(
                conf,
                flynnos_auth::engine::Confirmed::Redirect {
                    approved: false,
                    ..
                }
            ));
        })
        .unwrap();
    let (id, display, cookie) = open(&c, 4000);
    let mut ap = approve(Some("work"));
    if let Grants::Approve { display: d, .. } = &mut ap {
        *d = display.clone();
    }
    assert_eq!(run(&c, ap, "yes\n", 4000).0, Ok(0));
    let (tok, _) = dir(&c)
        .update(|s| {
            let url = match e.confirm(
                s,
                None,
                &id,
                &cookie,
                Decision::Approve {
                    pin: String::new(),
                    scopes: ScopeSet::new(),
                    label: "main".into(),
                },
                "source-a",
                5000,
                &rng,
                &|_, _| false,
            ) {
                flynnos_auth::engine::Confirmed::Redirect {
                    url,
                    approved: true,
                } => url,
                other => panic!("{other:?}"),
            };
            let code = url
                .split("code=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap()
                .to_string();
            e.token(
                s,
                &TokenRequest {
                    grant_type: Some("authorization_code".into()),
                    code: Some(code),
                    redirect_uri: Some("https://app.example/api/mcp/auth_callback".into()),
                    code_verifier: Some(VERIFIER.into()),
                    client_id: Some("https://client.example/oauth/metadata.json".into()),
                    resource: Some("https://mcp.example/mcp".into()),
                    ..Default::default()
                },
                6000,
                &rng,
            )
            .unwrap()
        })
        .unwrap();
    let st = dir(&c).read().unwrap();
    assert_eq!(st.grants[0].agent, "remote-claude-work");
    assert_eq!(st.grants[0].approved_by, "local");
    let (_, out) = run(&c, Grants::List, "", 7000);
    assert!(
        out.contains("remote-claude-work") && out.contains("live"),
        "{out}"
    );
    assert!(!out.contains(&tok.access_token) && !out.contains(&tok.refresh_token));
    // revoke
    assert!(
        run(
            &c,
            Grants::Revoke {
                id: Some("gnope".into())
            },
            "",
            8000
        )
        .0
        .is_err()
    );
    let gid = tok.grant_id.clone();
    assert_eq!(
        run(
            &c,
            Grants::Revoke {
                id: Some(gid.clone())
            },
            "",
            8000
        )
        .0,
        Ok(0)
    );
    assert!(
        e.check_access(&dir(&c).read().unwrap(), &tok.access_token, 8001)
            .is_none()
    );
    let (_, out) = run(&c, Grants::List, "", 9000);
    assert!(out.contains("revoked"), "{out}");
    assert_eq!(run(&c, Grants::Revoke { id: None }, "", 9000).0, Ok(0));
    std::fs::remove_dir_all(c.dirs.data.parent().unwrap()).unwrap();
}

#[test]
fn approve_needs_a_remote_section_and_a_data_dir() {
    let mut c = ctx("grants-noremote");
    c.config.remote = None;
    let g = Grants::Approve {
        display: "AAA-AAA".into(),
        scopes: None,
        label: None,
    };
    assert!(run(&c, g, "y\n", 0).0.unwrap_err().contains("[remote]"));
    c.dirs.data = c.dirs.data.join("missing");
    assert!(
        run(&c, Grants::List, "", 0)
            .0
            .unwrap_err()
            .contains("no data dir")
    );
}

#[test]
fn request_strings_are_shown_escaped() {
    assert_eq!(shown("a\x1b[31mb\n"), "a\\u{1b}[31mb\\n");
    assert_eq!(shown(&"x".repeat(300)).chars().count(), 201);
    let c = ctx("grants-escape");
    open(&c, 1000);
    dir(&c)
        .update(|s| s.consents[0].source = "evil\x1b]0;title\x07".into())
        .unwrap();
    let (_, out) = run(&c, Grants::Pending, "", 2000);
    assert!(!out.contains('\x1b') && !out.contains('\x07'), "{out:?}");
    assert!(out.contains("\\u{1b}"), "{out}");
    std::fs::remove_dir_all(c.dirs.data.parent().unwrap()).unwrap();
}

#[test]
fn the_data_dir_must_be_ours() {
    // our own temp dir passes; another user's is refused (needs root to
    // build, so only the check on our own is run here)
    let c = ctx("grants-owner");
    assert!(flynnos_auth::store::check_owner(&c.dirs.data).is_ok());
    std::fs::remove_dir_all(c.dirs.data.parent().unwrap()).unwrap();
}
