//! Pure parts of the `flynnos-mcp` binary: option parsing, the bearer-token
//! compare and the HTTP checks. Nothing here exits or reads the process
//! environment; the binary turns an `Err` into `die` and passes the
//! environment in, so every refusal can be tested.

use flynnos_platform::HomeZone;
use std::net::SocketAddr;

/// Options after parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opts {
    pub data: Option<String>,
    pub http: Option<SocketAddr>,
    pub agent: Option<String>,
    /// `--human flynn`: this connection is the owner as a person, writing
    /// through a trusted app. Writes are stamped `flynn` with role `human`
    /// (never the owner). Set only here, from the forced command.
    pub human: bool,
    pub session: String,
    /// Whether the session came from `--session` or `FLYNNOS_SESSION`
    /// (otherwise a stdio client of the shared service makes its own).
    pub session_set: bool,
    pub read_only: bool,
    pub token_env: Option<String>,
    pub allowed_hosts: Vec<String>,
    pub allowed_origins: Vec<String>,
    /// The home time zone (F-013): how dates shown to people are rendered.
    /// Stored instants stay UTC.
    pub time_zone: HomeZone,
    /// Run as the shared ledger service for `--data` (started by the stdio
    /// clients themselves; see `hub`).
    pub hub: bool,
    /// Seconds the shared ledger service stays up with no client.
    pub hub_idle: Option<u64>,
    /// Only join a ledger service that is already running: never start one,
    /// wait only a moment, fail clearly when there is none (`--join`).
    pub join: bool,
    /// Seconds a joining client waits for a service that is away, at the
    /// start and in the middle (`--join-wait`); `None` (also for 0) waits
    /// only a moment.
    pub join_wait: Option<u64>,
    /// The blob store directory (`upload`); default `blobs` beside `--data`.
    pub blobs: Option<String>,
    /// Directories `upload {path}` may read from (repeatable).
    pub upload_roots: Vec<String>,
    /// The blob store quota in bytes (`--blob-quota`).
    pub blob_quota: Option<u64>,
    /// A narrow door (`--allow-tools`, `--allow-ops`): only these tools and
    /// plan/apply ops, checked by the server on this connection.
    pub allow: Option<crate::hub::allow::AllowSpec>,
    /// `--shortcut card|capture` (FT-208): an iPhone Shortcut's door, one
    /// fixed verb that is not MCP on the wire (see [`crate::shortcut`]).
    pub shortcut: Option<crate::shortcut::Verb>,
}

/// What the command line asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Box<Opts>),
    Help,
}

/// One-line usage, printed for `--help`.
pub const USAGE: &str = "flynnos-mcp [--data FILE] [--http ADDR] [--agent NAME | --human flynn] [--session LABEL] [--read-only true|false] [--http-token-env VAR] [--allowed-host HOST]... [--allowed-origin ORIGIN]... [--time-zone IANA_NAME] [--hub] [--hub-idle SECS] [--join [--join-wait SECS]] [--blobs DIR] [--blob-quota BYTES] [--upload-root DIR]... [--allow-tools LIST [--allow-ops LIST [--limit OP:name=value:...]...]] [--shortcut card|capture]";

/// The longest `--join-wait`: a day.
const MAX_JOIN_WAIT: u64 = 86_400;

pub use crate::gem::FLAGS;
pub use flynnos_auth::client::HUMAN_NAME;

/// The environment values that seed the options (`FLYNNOS_AGENT`,
/// `FLYNNOS_SESSION`, `FLYNNOS_READ_ONLY`, `FLYNNOS_TIME_ZONE`).
#[derive(Debug, Default, Clone)]
pub struct EnvSeed {
    pub agent: Option<String>,
    pub session: Option<String>,
    pub read_only: Option<String>,
    pub time_zone: Option<String>,
}

/// A home zone from `--time-zone` or `FLYNNOS_TIME_ZONE`; `name` says which.
pub fn parse_zone(name: &str, v: &str) -> Result<HomeZone, String> {
    HomeZone::parse(v).map_err(|e| format!("{name}: {e} (try America/Phoenix)"))
}

pub fn parse_bool(name: &str, v: &str) -> Result<bool, String> {
    match v {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(format!("{name} must be true or false, got {v:?}")),
    }
}

/// Parse the arguments after the program name. The first problem found is
/// returned, in argument order, exactly as the binary reports it.
pub fn parse_args<I>(args: I, env: EnvSeed) -> Result<Parsed, String>
where
    I: IntoIterator<Item = String>,
{
    let mut o = Opts {
        data: None,
        http: None,
        agent: env.agent,
        human: false,
        session_set: env.session.is_some(),
        session: env.session.unwrap_or_else(|| "stdio".into()),
        read_only: false,
        token_env: None,
        allowed_hosts: Vec::new(),
        allowed_origins: Vec::new(),
        time_zone: HomeZone::default(),
        hub: false,
        hub_idle: None,
        join: false,
        join_wait: None,
        blobs: None,
        upload_roots: Vec::new(),
        blob_quota: None,
        allow: None,
        shortcut: None,
    };
    if let Some(v) = env.read_only {
        o.read_only = parse_bool("FLYNNOS_READ_ONLY", &v)?;
    }
    if let Some(v) = env.time_zone.filter(|v| !v.is_empty()) {
        o.time_zone = parse_zone("FLYNNOS_TIME_ZONE", &v)?;
    }
    let mut agent_flag = false;
    let mut join_wait: Option<u64> = None;
    let (mut allow_tools, mut allow_ops): (Option<String>, Option<String>) = (None, None);
    let mut limits: Vec<String> = Vec::new();
    let mut a = args.into_iter();
    while let Some(f) = a.next() {
        let mut val = |n: &str| a.next().ok_or_else(|| format!("{n} needs a value"));
        match f.as_str() {
            "--data" => o.data = Some(val("--data")?),
            "--http" => {
                o.http = Some(
                    val("--http")?
                        .parse()
                        .map_err(|_| "--http needs an address like 127.0.0.1:8787".to_string())?,
                )
            }
            "--agent" => {
                if o.human {
                    return Err("--agent cannot be used with --human".into());
                }
                agent_flag = true;
                o.agent = Some(val("--agent")?);
            }
            "--human" => {
                let n = val("--human")?;
                if !flynnos_auth::client::is_human_name(&n) || n != HUMAN_NAME {
                    return Err(format!("--human must be {HUMAN_NAME}, got {n:?}"));
                }
                if agent_flag {
                    return Err("--human cannot be used with --agent".into());
                }
                o.human = true;
                o.agent = Some(n);
            }
            "--session" => {
                o.session = val("--session")?;
                o.session_set = true;
            }
            "--read-only" => o.read_only = parse_bool("--read-only", &val("--read-only")?)?,
            "--http-token-env" => o.token_env = Some(val("--http-token-env")?),
            "--allowed-host" => o.allowed_hosts.push(val("--allowed-host")?),
            "--allowed-origin" => o.allowed_origins.push(val("--allowed-origin")?),
            "--time-zone" => o.time_zone = parse_zone("--time-zone", &val("--time-zone")?)?,
            "--hub" => o.hub = true,
            "--join" => o.join = true,
            "--join-wait" => {
                let secs = val("--join-wait")?.parse().ok();
                join_wait = Some(secs.filter(|s| *s <= MAX_JOIN_WAIT).ok_or_else(|| {
                    format!("--join-wait needs a number of seconds, 0 to {MAX_JOIN_WAIT}")
                })?);
            }
            "--hub-idle" => {
                o.hub_idle = Some(
                    val("--hub-idle")?
                        .parse()
                        .map_err(|_| "--hub-idle needs a number of seconds".to_string())?,
                )
            }
            "--blobs" => o.blobs = Some(val("--blobs")?),
            "--upload-root" => o.upload_roots.push(val("--upload-root")?),
            "--blob-quota" => {
                o.blob_quota = Some(
                    val("--blob-quota")?
                        .parse()
                        .map_err(|_| "--blob-quota needs a number of bytes".to_string())?,
                )
            }
            "--allow-tools" if allow_tools.is_some() => {
                return Err("--allow-tools is given twice; give one list".into());
            }
            "--allow-ops" if allow_ops.is_some() => {
                return Err("--allow-ops is given twice; give one list".into());
            }
            "--limit" => limits.push(val("--limit")?),
            "--allow-tools" => allow_tools = Some(val("--allow-tools")?),
            "--allow-ops" => allow_ops = Some(val("--allow-ops")?),
            "--shortcut" if o.shortcut.is_some() => {
                return Err("--shortcut is given twice; a key has one verb".into());
            }
            "--shortcut" => o.shortcut = Some(crate::shortcut::Verb::parse(&val("--shortcut")?)?),
            "-h" | "--help" => return Ok(Parsed::Help),
            other => return Err(format!("unknown argument {other}; try --help")),
        }
    }
    o.allow = match (allow_tools, allow_ops) {
        (None, None) => None,
        (None, Some(_)) => return Err("--allow-ops needs --allow-tools".into()),
        (Some(t), ops) => {
            Some(crate::hub::allow::AllowSpec::parse(&t, ops.as_deref())?.with_limits(&limits)?)
        }
    };
    if o.allow.is_none() && !limits.is_empty() {
        return Err("--limit needs --allow-tools and --allow-ops".into());
    }
    // the shared service serves many clients: a door narrows its own
    // connection (each client's list travels in its hello), never the hub
    if o.shortcut.is_some() {
        // a Shortcut key has one verb and its own narrow door, set by the
        // verb: nothing else may be asked of it
        if o.data.is_none() || o.agent.is_none() || o.human {
            return Err("--shortcut needs --data and --agent NAME (not --human)".into());
        }
        if o.hub
            || o.http.is_some()
            || o.allow.is_some()
            || !o.upload_roots.is_empty()
            || o.blobs.is_some()
            || o.blob_quota.is_some()
            || o.token_env.is_some()
            || !o.allowed_hosts.is_empty()
            || !o.allowed_origins.is_empty()
        {
            return Err(
                "--shortcut takes only --data, --agent, --session, --time-zone and --read-only true; its door is fixed by the verb".into(),
            );
        }
    }
    if o.join && (o.data.is_none() || o.hub || o.http.is_some() || o.shortcut.is_some()) {
        return Err(
            "--join needs --data and cannot be used with --hub, --http or --shortcut".into(),
        );
    }
    if join_wait.is_some() && !o.join {
        return Err("--join-wait needs --join".into());
    }
    o.join_wait = join_wait.filter(|s| *s > 0);
    if o.hub && o.allow.is_some() {
        return Err("--allow-tools narrows one client's door; it cannot be used with --hub".into());
    }
    if o.hub && (o.data.is_none() || o.http.is_some()) {
        return Err("--hub needs --data and cannot be used with --http".into());
    }
    // path uploads read this machine's files: only for a stdio server that
    // serves one client itself (not over HTTP, not the shared service, which
    // cannot tie roots to each client yet)
    if !o.upload_roots.is_empty() && (o.http.is_some() || o.hub || o.data.is_some()) {
        return Err(
            "--upload-root is only for a stdio server without --data, --http or --hub for now; other clients upload base64".into(),
        );
    }
    if o.human && (o.http.is_some() || o.hub) {
        return Err(
            "--human is for a stdio connection; it cannot be used with --http or --hub".into(),
        );
    }
    Ok(Parsed::Run(Box::new(o)))
}

/// An agent or session name: 1 to 48 characters of letters, digits, `.`, `_`, `-`.
pub fn ok_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// An agent name a local client may use: [`ok_name`] and not the reserved
/// `remote-` prefix, which only remote grants write as.
pub fn ok_local_agent(s: &str) -> bool {
    ok_name(s)
        && !flynnos_auth::client::is_remote_name(s)
        && !flynnos_auth::client::is_human_name(s)
}

/// Equal bytes, in time that does not depend on where they first differ.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut d = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        d |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    d == 0
}

/// Does this `Authorization` header value match the expected bearer token?
pub fn bearer_ok(header: Option<&str>, token: &str) -> bool {
    let want = format!("Bearer {token}");
    header.is_some_and(|v| ct_eq(v.as_bytes(), want.as_bytes()))
}

/// The bearer token from the environment (read through `lookup`), checked
/// against the bind address. Called before anything is opened or locked.
pub fn http_token(
    o: &Opts,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<Option<String>, String> {
    let Some(addr) = o.http else {
        return Ok(None);
    };
    let token = match &o.token_env {
        Some(v) => Some(lookup(v).ok_or_else(|| format!("{v} is not set"))?),
        None => None,
    };
    if !addr.ip().is_loopback() {
        if token.is_none() {
            return Err(
                "refusing to listen on a non-loopback address without --http-token-env".into(),
            );
        }
        if o.allowed_hosts.is_empty() {
            return Err(
                "a non-loopback --http address needs --allowed-host (the Host names clients use)"
                    .into(),
            );
        }
    }
    Ok(token)
}

/// Stateless (spec 2026-07-28 section 2.1), Host and Origin checked.
pub fn http_config(
    o: &Opts,
) -> rmcp::transport::streamable_http_server::StreamableHttpServerConfig {
    // A request that carries an Origin must match this list; with none given,
    // only loopback pages may call a loopback server.
    let mut origins = o.allowed_origins.clone();
    if origins.is_empty() {
        origins = ["http://localhost:*", "http://127.0.0.1:*", "http://[::1]:*"]
            .map(String::from)
            .to_vec();
    }
    let mut c = rmcp::transport::streamable_http_server::StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_allowed_origins(origins)
        .enforce_origin_validation();
    if !o.allowed_hosts.is_empty() {
        c = c.with_allowed_hosts(o.allowed_hosts.clone());
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn run(args: &[&str]) -> Result<Opts, String> {
        run_env(args, EnvSeed::default())
    }

    fn run_env(args: &[&str], env: EnvSeed) -> Result<Opts, String> {
        match parse_args(s(args), env)? {
            Parsed::Run(o) => Ok(*o),
            Parsed::Help => panic!("unexpected help"),
        }
    }

    #[test]
    fn upload_roots_only_for_a_plain_stdio_server() {
        assert_eq!(run(&["--upload-root", "/x"]).unwrap().upload_roots, ["/x"]);
        for bad in [
            &["--upload-root", "/x", "--http", "127.0.0.1:1"][..],
            &["--upload-root", "/x", "--data", "l"][..],
            &["--upload-root", "/x", "--hub", "--data", "l"][..],
        ] {
            assert!(run(bad).unwrap_err().contains("--upload-root"), "{bad:?}");
        }
        assert_eq!(
            run(&["--blob-quota", "1000"]).unwrap().blob_quota,
            Some(1000)
        );
        assert!(run(&["--blob-quota", "lots"]).is_err());
    }

    fn opts_http(addr: &str) -> Opts {
        run(&["--http", addr]).unwrap()
    }

    // ---- ct_eq ----

    #[test]
    fn ct_eq_accepts_only_the_exact_bytes() {
        assert!(ct_eq(b"Bearer s3cret", b"Bearer s3cret"));
        assert!(ct_eq(b"", b""));
        // wrong, same length, differing at the first, middle and last byte
        assert!(!ct_eq(b"Bearer s3cret", b"Xearer s3cret"));
        assert!(!ct_eq(b"Bearer s3cret", b"Bearer sXcret"));
        assert!(!ct_eq(b"Bearer s3cret", b"Bearer s3creX"));
        // shorter, longer, empty
        assert!(!ct_eq(b"Bearer s3cret", b"Bearer s3cre"));
        assert!(!ct_eq(b"Bearer s3cret", b"Bearer s3crett"));
        assert!(!ct_eq(b"Bearer s3cret", b""));
        assert!(!ct_eq(b"", b"Bearer s3cret"));
        // a longer input whose extra bytes are zero is still a different token
        assert!(!ct_eq(b"ab", b"ab\0"));
        assert!(!ct_eq(b"ab\0", b"ab"));
        assert!(!ct_eq(b"ab\0\0", b"ab"));
        // equal lengths, one byte differing by a single bit
        assert!(!ct_eq(b"a", b"b"));
        assert!(!ct_eq(&[0x00], &[0x01]));
        assert!(!ct_eq(&[0x80], &[0x00]));
    }

    #[test]
    fn bearer_ok_refuses_wrong_short_long_empty_and_missing() {
        assert!(bearer_ok(Some("Bearer tok"), "tok"));
        assert!(!bearer_ok(Some("Bearer tox"), "tok"));
        assert!(!bearer_ok(Some("Bearer to"), "tok"));
        assert!(!bearer_ok(Some("Bearer tokk"), "tok"));
        assert!(!bearer_ok(Some(""), "tok"));
        assert!(!bearer_ok(None, "tok"));
        // the scheme matters: the bare token is not enough
        assert!(!bearer_ok(Some("tok"), "tok"));
        assert!(!bearer_ok(Some("bearer tok"), "tok"));
    }

    #[test]
    fn the_human_name_is_reserved_and_only_the_flag_sets_it() {
        assert!(!ok_local_agent("flynn") && !ok_local_agent("Flynn"));
        assert!(ok_local_agent("flynnbot"));
        let p = |a: &[&str], env: EnvSeed| parse_args(a.iter().map(|s| s.to_string()), env);
        let Ok(Parsed::Run(o)) = p(
            &["--human", "flynn", "--session", "mac-app"],
            EnvSeed::default(),
        ) else {
            panic!("--human flynn should parse");
        };
        assert!(o.human && o.agent.as_deref() == Some("flynn"));
        // an environment agent does not make a human, and --human wins over it
        let env = EnvSeed {
            agent: Some("flynn".into()),
            ..EnvSeed::default()
        };
        let Ok(Parsed::Run(o)) = p(&[], env) else {
            panic!()
        };
        assert!(!o.human, "FLYNNOS_AGENT=flynn must not make a human");
        assert!(p(&["--human", "bob"], EnvSeed::default()).is_err());
        assert!(p(&["--human"], EnvSeed::default()).is_err());
        assert!(p(&["--agent", "a", "--human", "flynn"], EnvSeed::default()).is_err());
        assert!(p(&["--human", "flynn", "--agent", "a"], EnvSeed::default()).is_err());
        assert!(
            p(
                &["--human", "flynn", "--http", "127.0.0.1:1"],
                EnvSeed::default()
            )
            .is_err()
        );
        assert!(
            p(
                &["--human", "flynn", "--hub", "--data", "x"],
                EnvSeed::default()
            )
            .is_err()
        );
    }

    #[test]
    fn remote_prefix_is_reserved_for_local_agents() {
        assert!(ok_local_agent("claude"));
        assert!(ok_local_agent("remotely"));
        assert!(!ok_local_agent("remote-claude"));
        assert!(ok_name("remote-claude"), "still a well-formed name");
    }

    // ---- ok_name ----

    #[test]
    fn ok_name_rules() {
        assert!(ok_name("a"));
        assert!(ok_name("Agent-1_x.y"));
        assert!(ok_name(&"a".repeat(48)));
        assert!(!ok_name(""));
        assert!(!ok_name(&"a".repeat(49)));
        for bad in ["a b", "a/b", "a:b", "a\n", "é", "a;b", "a\0"] {
            assert!(!ok_name(bad), "{bad:?}");
        }
        // each allowed punctuation mark, alone and with letters
        for good in [".", "_", "-", "a.b", "a_b", "a-b", "0", "Z"] {
            assert!(ok_name(good), "{good:?}");
        }
        // bytes just outside each alphanumeric range
        for bad in ["/", ":", "@", "[", "`", "{"] {
            assert!(!ok_name(bad), "{bad:?}");
        }
    }

    // ---- parse_bool ----

    #[test]
    fn parse_bool_values() {
        for t in ["true", "1", "yes", "on"] {
            assert_eq!(parse_bool("X", t), Ok(true), "{t}");
        }
        for f in ["false", "0", "no", "off"] {
            assert_eq!(parse_bool("X", f), Ok(false), "{f}");
        }
        for bad in ["", "TRUE", "True", "2", "y", "n", "maybe", " true"] {
            let e = parse_bool("--read-only", bad).unwrap_err();
            assert!(e.contains("--read-only must be true or false"), "{e}");
            assert!(e.contains(&format!("{bad:?}")), "{e}");
        }
    }

    // ---- option parsing ----

    #[test]
    fn defaults() {
        let o = run(&[]).unwrap();
        assert_eq!(o.data, None);
        assert_eq!(o.http, None);
        assert_eq!(o.agent, None);
        assert_eq!(o.session, "stdio");
        assert!(!o.session_set);
        assert!(run(&["--session", "x"]).unwrap().session_set);
        assert!(!o.read_only);
        assert_eq!(o.token_env, None);
        assert!(o.allowed_hosts.is_empty());
        assert!(o.allowed_origins.is_empty());
    }

    #[test]
    fn a_narrow_door_is_read_and_checked() {
        let Parsed::Run(o) = parse_args(
            [
                "--data",
                "x",
                "--agent",
                "periscope",
                "--allow-tools",
                "brief,get,comment,plan,apply",
                "--allow-ops",
                "link",
            ]
            .map(String::from),
            EnvSeed::default(),
        )
        .unwrap() else {
            panic!("help")
        };
        let a = o.allow.unwrap();
        assert_eq!(a.tools.len(), 5);
        assert_eq!(a.ops.iter().collect::<Vec<_>>(), ["link"]);
        for (args, says) in [
            (&["--allow-ops", "link"][..], "needs --allow-tools"),
            (&["--allow-tools", "get,plan"][..], "needs --allow-ops"),
            (&["--allow-tools", "get,rm"][..], "rm is not a tool"),
            (
                &["--allow-tools", "get", "--allow-tools", "claim"][..],
                "--allow-tools is given twice",
            ),
            (
                &[
                    "--allow-tools",
                    "plan",
                    "--allow-ops",
                    "link",
                    "--allow-ops",
                    "close",
                ][..],
                "--allow-ops is given twice",
            ),
            (
                &["--allow-tools", "plan", "--allow-ops", "lnik"][..],
                "lnik is not an op kind",
            ),
            (
                &["--hub", "--data", "x", "--allow-tools", "get"][..],
                "cannot be used with --hub",
            ),
        ] {
            let e = parse_args(args.iter().map(|s| s.to_string()), EnvSeed::default()).unwrap_err();
            assert!(e.contains(says), "{args:?}: {e}");
        }
    }

    #[test]
    fn a_shortcut_door_has_one_verb_and_no_other_options() {
        use crate::shortcut::Verb;
        let base = ["--data", "x", "--agent", "phone-card"];
        let run = |extra: &[&str]| {
            parse_args(
                base.iter().chain(extra).map(|s| s.to_string()),
                EnvSeed::default(),
            )
        };
        let Ok(Parsed::Run(o)) = run(&["--shortcut", "card"]) else {
            panic!("card");
        };
        assert_eq!(o.shortcut, Some(Verb::Card));
        let Ok(Parsed::Run(o)) = run(&["--shortcut", "capture", "--read-only", "false"]) else {
            panic!("capture");
        };
        assert_eq!(o.shortcut, Some(Verb::Capture));
        for (extra, says) in [
            (&["--shortcut", "shell"][..], "card or capture"),
            (&["--shortcut"], "needs a value"),
            (
                &["--shortcut", "card", "--shortcut", "capture"],
                "given twice",
            ),
            (
                &["--shortcut", "card", "--allow-tools", "find"],
                "its door is fixed",
            ),
            (
                &["--shortcut", "card", "--http", "127.0.0.1:1"],
                "its door is fixed",
            ),
            (&["--shortcut", "card", "--blobs", "b"], "its door is fixed"),
        ] {
            let e = run(extra).unwrap_err();
            assert!(e.contains(says), "{extra:?}: {e}");
        }
        for args in [
            &["--agent", "phone", "--shortcut", "card"][..],
            &["--data", "x", "--shortcut", "card"],
            &["--data", "x", "--human", "flynn", "--shortcut", "card"],
            &["--hub", "--data", "x", "--agent", "p", "--shortcut", "card"],
        ] {
            let e = parse_args(args.iter().map(|s| s.to_string()), EnvSeed::default()).unwrap_err();
            assert!(e.contains("--shortcut"), "{args:?}: {e}");
        }
    }

    #[test]
    fn flags_list_matches_usage_and_parser() {
        for (flag, _, _) in FLAGS {
            assert!(USAGE.contains(flag), "{flag} missing from USAGE");
            let e = parse_args(vec![(*flag).to_string()], EnvSeed::default()).err();
            assert!(
                !e.unwrap_or_default().contains("unknown argument"),
                "{flag} is not read by parse_args"
            );
        }
        assert_eq!(
            USAGE.matches("--").count(),
            FLAGS.len(),
            "USAGE has a flag FLAGS lacks"
        );
    }

    #[test]
    fn every_flag_is_read() {
        let o = run(&[
            "--data",
            "items.db",
            "--http",
            "127.0.0.1:8787",
            "--agent",
            "bot",
            "--session",
            "s1",
            "--read-only",
            "true",
            "--http-token-env",
            "TOK",
            "--allowed-host",
            "a.example",
            "--allowed-host",
            "b.example",
            "--allowed-origin",
            "https://o1",
            "--allowed-origin",
            "https://o2",
        ])
        .unwrap();
        assert_eq!(o.data.as_deref(), Some("items.db"));
        assert_eq!(o.http, Some("127.0.0.1:8787".parse().unwrap()));
        assert_eq!(o.agent.as_deref(), Some("bot"));
        assert_eq!(o.session, "s1");
        assert!(o.read_only);
        assert_eq!(o.token_env.as_deref(), Some("TOK"));
        assert_eq!(o.allowed_hosts, s(&["a.example", "b.example"]));
        assert_eq!(o.allowed_origins, s(&["https://o1", "https://o2"]));
    }

    #[test]
    fn env_seeds_and_flags_override() {
        let env = EnvSeed {
            agent: Some("envbot".into()),
            session: Some("envsess".into()),
            read_only: Some("1".into()),
            ..EnvSeed::default()
        };
        let o = run_env(&[], env.clone()).unwrap();
        assert_eq!(o.agent.as_deref(), Some("envbot"));
        assert_eq!(o.session, "envsess");
        assert!(o.read_only);
        let o = run_env(
            &["--agent", "b", "--session", "s", "--read-only", "false"],
            env,
        )
        .unwrap();
        assert_eq!(o.agent.as_deref(), Some("b"));
        assert_eq!(o.session, "s");
        assert!(!o.read_only);
    }

    #[test]
    fn bad_env_read_only_is_refused() {
        let env = EnvSeed {
            read_only: Some("sometimes".into()),
            ..EnvSeed::default()
        };
        let e = run_env(&[], env).unwrap_err();
        assert!(e.contains("FLYNNOS_READ_ONLY must be true or false"), "{e}");
    }

    #[test]
    fn time_zone_default_flag_env_and_refusal() {
        assert_eq!(run(&[]).unwrap().time_zone.name(), "America/Phoenix");
        let o = run(&["--time-zone", "Europe/Berlin"]).unwrap();
        assert_eq!(o.time_zone.name(), "Europe/Berlin");
        let env = EnvSeed {
            time_zone: Some("America/New_York".into()),
            ..EnvSeed::default()
        };
        assert_eq!(
            run_env(&[], env.clone()).unwrap().time_zone.name(),
            "America/New_York"
        );
        // The flag beats the environment.
        let o = run_env(&["--time-zone", "Asia/Tokyo"], env).unwrap();
        assert_eq!(o.time_zone.name(), "Asia/Tokyo");
        let e = run(&["--time-zone", "Mars/Olympus"]).unwrap_err();
        assert!(
            e.contains("--time-zone") && e.contains("Mars/Olympus"),
            "{e}"
        );
        let bad = EnvSeed {
            time_zone: Some("nope".into()),
            ..EnvSeed::default()
        };
        assert!(run_env(&[], bad).unwrap_err().contains("FLYNNOS_TIME_ZONE"));
        assert!(run(&["--time-zone"]).unwrap_err().contains("needs a value"));
    }

    #[test]
    fn help_and_unknown_and_missing_values() {
        assert_eq!(parse_args(s(&["-h"]), EnvSeed::default()), Ok(Parsed::Help));
        assert_eq!(
            parse_args(s(&["--help"]), EnvSeed::default()),
            Ok(Parsed::Help)
        );
        // an earlier error wins over a later --help, as the binary reports
        assert!(run(&["--bogus", "--help"]).is_err());
        let e = run(&["--bogus"]).unwrap_err();
        assert_eq!(e, "unknown argument --bogus; try --help");
        for f in [
            "--data",
            "--http",
            "--agent",
            "--session",
            "--read-only",
            "--http-token-env",
            "--allowed-host",
            "--allowed-origin",
        ] {
            assert_eq!(run(&[f]).unwrap_err(), format!("{f} needs a value"));
        }
        assert!(
            run(&["--http", "not-an-address"])
                .unwrap_err()
                .contains("--http needs an address")
        );
        assert!(run(&["--http", "127.0.0.1"]).is_err()); // no port
        assert!(run(&["--read-only", "maybe"]).is_err());
    }

    #[test]
    fn join_flag() {
        assert!(run(&["--data", "l", "--join"]).unwrap().join);
        assert!(!run(&["--data", "l"]).unwrap().join);
        for bad in [
            &["--join"][..],
            &["--join", "--data", "l", "--hub"][..],
            &["--join", "--data", "l", "--http", "127.0.0.1:1"][..],
        ] {
            assert!(run(bad).unwrap_err().contains("--join"), "{bad:?}");
        }
    }

    #[test]
    fn join_wait_flag() {
        let wait = |v: &str| run(&["--data", "l", "--join", "--join-wait", v]).map(|o| o.join_wait);
        assert_eq!(run(&["--data", "l", "--join"]).unwrap().join_wait, None);
        assert_eq!(wait("0"), Ok(None));
        assert_eq!(wait("900"), Ok(Some(900)));
        for bad in ["", "-1", "15m", "86401"] {
            assert!(wait(bad).unwrap_err().contains("seconds"), "{bad:?}");
        }
        let e = run(&["--data", "l", "--join-wait", "9"]).unwrap_err();
        assert!(e.contains("needs --join"), "{e}");
    }

    #[test]
    fn hub_flags() {
        let o = run(&["--data", "l", "--hub", "--hub-idle", "5"]).unwrap();
        assert!(o.hub);
        assert_eq!(o.hub_idle, Some(5));
        assert!(!run(&[]).unwrap().hub);
        assert!(run(&["--hub"]).unwrap_err().contains("--hub needs --data"));
        assert!(
            run(&["--hub", "--data", "l", "--http", "127.0.0.1:1"])
                .unwrap_err()
                .contains("--http")
        );
        assert!(run(&["--hub-idle", "x"]).unwrap_err().contains("seconds"));
        assert!(run(&["--hub-idle"]).unwrap_err().contains("needs a value"));
    }

    // ---- http_token: the non-loopback rules ----

    fn env_with(name: &'static str, val: &'static str) -> impl Fn(&str) -> Option<String> {
        move |k| (k == name).then(|| val.to_string())
    }

    #[test]
    fn no_http_means_no_token_check() {
        let o = run(&["--http-token-env", "TOK"]).unwrap();
        assert_eq!(http_token(&o, |_| None), Ok(None));
    }

    #[test]
    fn loopback_needs_no_token() {
        for a in ["127.0.0.1:1", "[::1]:1", "127.1.2.3:9"] {
            let o = opts_http(a);
            assert_eq!(http_token(&o, |_| None), Ok(None), "{a}");
        }
    }

    #[test]
    fn loopback_with_token_env_reads_it() {
        let o = run(&["--http", "127.0.0.1:1", "--http-token-env", "TOK"]).unwrap();
        assert_eq!(
            http_token(&o, env_with("TOK", "abc")),
            Ok(Some("abc".into()))
        );
        // asking for a token that is not set is refused even on loopback
        let e = http_token(&o, |_| None).unwrap_err();
        assert_eq!(e, "TOK is not set");
        // only the named variable is read
        assert!(http_token(&o, env_with("OTHER", "abc")).is_err());
    }

    #[test]
    fn non_loopback_without_token_is_refused() {
        for a in ["0.0.0.0:80", "192.0.2.1:80", "[::]:80", "[2001:db8::1]:80"] {
            let o = run(&["--http", a, "--allowed-host", "h"]).unwrap();
            let e = http_token(&o, |_| None).unwrap_err();
            assert!(e.contains("without --http-token-env"), "{a}: {e}");
        }
    }

    #[test]
    fn non_loopback_without_allowed_host_is_refused() {
        let o = run(&["--http", "0.0.0.0:80", "--http-token-env", "TOK"]).unwrap();
        let e = http_token(&o, env_with("TOK", "t")).unwrap_err();
        assert!(e.contains("needs --allowed-host"), "{e}");
    }

    #[test]
    fn non_loopback_with_token_and_host_is_accepted() {
        let o = run(&[
            "--http",
            "0.0.0.0:80",
            "--http-token-env",
            "TOK",
            "--allowed-host",
            "mcp.example",
        ])
        .unwrap();
        assert_eq!(http_token(&o, env_with("TOK", "t")), Ok(Some("t".into())));
        // a missing variable is still refused first
        assert_eq!(http_token(&o, |_| None).unwrap_err(), "TOK is not set");
    }

    // ---- host / origin lists ----

    #[test]
    fn default_origins_are_loopback_only_and_hosts_unset() {
        let c = http_config(&opts_http("127.0.0.1:1"));
        assert_eq!(
            c.allowed_origins,
            s(&["http://localhost:*", "http://127.0.0.1:*", "http://[::1]:*"])
        );
        assert_eq!(
            c.allowed_hosts,
            rmcp::transport::streamable_http_server::StreamableHttpServerConfig::default()
                .allowed_hosts
        );
    }

    #[test]
    fn given_origins_replace_the_defaults_and_hosts_are_set() {
        let o = run(&[
            "--http",
            "127.0.0.1:1",
            "--allowed-origin",
            "https://app.example",
            "--allowed-host",
            "mcp.example",
        ])
        .unwrap();
        let c = http_config(&o);
        assert_eq!(c.allowed_origins, s(&["https://app.example"]));
        assert_eq!(c.allowed_hosts, s(&["mcp.example"]));
    }
}
