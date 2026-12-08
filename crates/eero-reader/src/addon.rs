//! The Home Assistant add-on's login. An add-on cannot ask questions, so the
//! login is driven by two options Flynn fills in:
//!
//! 1. `login_identity` (phone or email): on start, eero sends a code. The
//!    token eero hands back for it is kept in a 0600 "pending" file in /data.
//! 2. `login_code`: on the next start the code is verified, the session token
//!    is written to the session file (0600, /data) and the pending file goes.
//!
//! `eero-reader login-step` prints one word for the run script, which then
//! clears the options it has used: `none`, `waiting`, `code_sent`,
//! `logged_in`, `failed`. Nothing secret is ever printed.

use crate::api::{ApiError, Eero};
use crate::http::Transport;
use crate::secret::Secret;
use crate::session::Store;
use serde_json::Value;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Step {
    /// No login options set (or already logged in and nothing to do).
    None,
    /// An identity is set, a code was sent earlier, no code entered yet.
    Waiting,
    CodeSent,
    LoggedIn,
    /// The code was wrong or the pending login is gone; start again.
    Failed,
}

impl Step {
    pub fn word(self) -> &'static str {
        match self {
            Step::None => "none",
            Step::Waiting => "waiting",
            Step::CodeSent => "code_sent",
            Step::LoggedIn => "logged_in",
            Step::Failed => "failed",
        }
    }
}

fn opt(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn plausible(s: &str) -> bool {
    if s.contains('@') {
        return s.len() >= 5 && !s.contains(char::is_whitespace);
    }
    s.chars().filter(char::is_ascii_digit).count() >= 7
        && s.chars()
            .all(|c| c.is_ascii_digit() || "+ -().".contains(c))
}

/// The pending file's marker for "no login waiting" (the token in it is blanked).
const USED: &str = "used";

fn used_up<P: Store>(pending: &P) {
    let _ = pending.save(&crate::secret::Secret::new(USED));
}

/// Phone numbers are sent the way eero wants them (`+` and digits only, so
/// `+1 (555) 555-0123` becomes `+15555550123`); emails are lower-cased.
pub fn normalize_identity(s: &str) -> String {
    let s = s.trim();
    if s.contains('@') {
        return s.to_lowercase();
    }
    let digits: String = s.chars().filter(char::is_ascii_digit).collect();
    if s.starts_with('+') {
        format!("+{digits}")
    } else {
        digits
    }
}

/// A short fingerprint of the identity a pending login was started for (FNV-1a
/// 64, so it is stable between builds). The identity itself is never stored.
pub fn identity_hash(identity: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in normalize_identity(identity).bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

const WHO: char = '|';

/// The pending file holds `token|identity-hash`. An older file (token only) has
/// no hash and so never matches an identity.
fn split_pending(s: &Secret) -> (Secret, Option<String>) {
    match s.expose().rsplit_once(WHO) {
        Some((t, h)) => (Secret::new(t), Some(h.to_string())),
        None => (s.clone(), None),
    }
}

fn live_pending<P: Store>(pending: &P) -> Option<(Secret, Option<String>)> {
    pending
        .load()
        .ok()
        .filter(|t| t.expose() != USED)
        .map(|t| split_pending(&t))
}

/// `msg` gets human text for the add-on log (no secrets).
pub fn login_step<T: Transport, S: Store, P: Store>(
    options: &Value,
    api: &Eero<T>,
    session: &S,
    pending: &P,
    msg: &mut dyn FnMut(&str),
) -> Step {
    let identity = opt(options, "login_identity");
    let code = opt(options, "login_code");
    if let Ok(current) = session.load() {
        if identity.is_none() && code.is_none() {
            return Step::None;
        }
        // Login options are set while a session file exists: either leftovers
        // from a login that worked, or Flynn logging in again because eero ended
        // the session. One read tells which.
        match api.account(&current) {
            Ok(_) => {
                msg("Already logged in to eero; the login options are not needed (clearing them).");
                // clearing is the run script's job: report logged_in so it does
                return Step::LoggedIn;
            }
            Err(ApiError::Status {
                code: 400..=403, ..
            }) => {
                msg("The stored eero session no longer works; logging in again.");
            }
            Err(e) => {
                msg(&format!(
                    "Could not check the stored eero session ({e}); leaving the login options for the next start."
                ));
                return Step::None;
            }
        }
    }
    if let Some(code) = code {
        let Some((token, who)) = live_pending(pending) else {
            msg(
                "A login code was entered but no code was requested. Set login_identity first (and clear login_code).",
            );
            return Step::Failed;
        };
        if let (Some(id), Some(h)) = (&identity, &who)
            && identity_hash(id) != *h
        {
            used_up(pending);
            msg(
                "login_identity was changed after the code was requested, so that code is not for it. Save login_identity again (without login_code) to get a new code.",
            );
            return Step::Failed;
        }
        if code.len() > 12 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
            used_up(pending);
            msg(
                "That does not look like a verification code. Request a new one by restarting with login_identity set.",
            );
            return Step::Failed;
        }
        return match api.login_verify(&token, &code) {
            Ok(()) => match session.save(&token) {
                Ok(()) => {
                    msg("eero login complete; the session is stored in the add-on's private data.");
                    // the pending file holds the same token; blank it
                    used_up(pending);
                    Step::LoggedIn
                }
                Err(e) => {
                    msg(&format!("Logged in but could not store the session: {e}"));
                    Step::Failed
                }
            },
            Err(e) => {
                // a rejected code is spent: the next start with login_identity
                // set asks eero for a new one instead of waiting forever
                used_up(pending);
                let hint = if matches!(&e, ApiError::Status { error, .. } if error.contains("session"))
                {
                    " The pending login is no longer valid on eero's side (it expired, or eero never started it for this identity)."
                } else {
                    ""
                };
                msg(&format!(
                    "eero rejected the code ({e}).{hint} Set login_identity again to get a new one."
                ));
                Step::Failed
            }
        };
    }
    let Some(identity) = identity else {
        return Step::None;
    };
    let want = identity_hash(&identity);
    if let Some((_, who)) = live_pending(pending) {
        if who.as_deref() == Some(want.as_str()) {
            msg("Waiting for login_code: paste the code eero sent, save, and restart the add-on.");
            return Step::Waiting;
        }
        msg("login_identity changed since the last code was requested; starting a new login.");
        used_up(pending);
    }
    if !plausible(&identity) {
        msg("login_identity does not look like a phone number (with +country code) or an email.");
        return Step::Failed;
    }
    let sent_to = normalize_identity(&identity);
    match api.login_start_reply(&sent_to) {
        Ok((token, reply)) => {
            match pending.save(&Secret::new(format!("{}{WHO}{want}", token.expose()))) {
                Ok(()) => {
                    msg(&format!(
                        "eero accepted the login request (HTTP {}, reply fields: {}).",
                        reply.status,
                        if reply.fields.is_empty() {
                            "none".to_string()
                        } else {
                            reply.fields.join(", ")
                        }
                    ));
                    msg(
                        "eero is sending a code by SMS or email. Paste it into login_code, save, and restart the add-on. If nothing arrives within a minute, eero may not know this phone number or email: check the country code and that it is an eero admin's login.",
                    );
                    Step::CodeSent
                }
                Err(e) => {
                    msg(&format!("Could not keep the pending login: {e}"));
                    Step::Failed
                }
            }
        }
        Err(e) => {
            let hint = match &e {
                ApiError::Status { code, error }
                    if matches!(code, 404 | 422)
                        || [
                            "unknown",
                            "not_found",
                            "no_such",
                            "login",
                            "user",
                            "identity",
                        ]
                        .iter()
                        .any(|k| error.contains(k)) =>
                {
                    " eero does not recognise this phone number or email; use the one on the eero admin account, with the country code."
                }
                _ => "",
            };
            msg(&format!("eero would not send a code: {e}.{hint}"));
            Step::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::Fake;
    use crate::secret::Secret;
    use crate::session::mem::Mem;
    use serde_json::json;

    fn api(verify: u16) -> Eero<Fake> {
        let f = Fake::default();
        f.on(
            "POST",
            "/2.2/login",
            200,
            r#"{"meta":{"code":200},"data":{"user_token":"tok-SYNTHETIC-PENDING"}}"#,
        );
        let body = if verify == 200 {
            r#"{"meta":{"code":200},"data":{}}"#
        } else {
            r#"{"meta":{"code":401,"error":"error.verification.invalid"}}"#
        };
        f.on("POST", "/2.2/login/verify", verify, body);
        f.on(
            "GET",
            "/2.2/account",
            200,
            r#"{"meta":{"code":200},"data":{"networks":{"data":[]}}}"#,
        );
        Eero::new(f)
    }

    fn run(opts: Value, api: &Eero<Fake>, s: &Mem, p: &Mem) -> (Step, String) {
        let mut log = String::new();
        let st = login_step(&opts, api, s, p, &mut |m| {
            log.push_str(m);
            log.push('\n');
        });
        (st, log)
    }

    #[test]
    fn nothing_set_does_nothing() {
        let (a, s, p) = (api(200), Mem::default(), Mem::default());
        assert_eq!(run(json!({}), &a, &s, &p).0, Step::None);
        assert!(a.transport.seen.lock().unwrap().is_empty());
    }

    #[test]
    fn two_restarts_log_in_and_no_secret_reaches_the_log() {
        let (a, s, p) = (api(200), Mem::default(), Mem::default());
        let (st, log) = run(
            json!({"login_identity": "someone@example.test"}),
            &a,
            &s,
            &p,
        );
        assert_eq!(st, Step::CodeSent);
        assert!(s.load().is_err());
        // restarted with the identity still set: no second SMS
        let (st, _) = run(
            json!({"login_identity": "someone@example.test"}),
            &a,
            &s,
            &p,
        );
        assert_eq!(st, Step::Waiting);
        assert_eq!(a.transport.count("POST", "/2.2/login"), 1);
        // the code is pasted
        let (st, log2) = run(
            json!({"login_identity": "someone@example.test", "login_code": "123456"}),
            &a,
            &s,
            &p,
        );
        assert_eq!(st, Step::LoggedIn);
        assert_eq!(s.load().unwrap().expose(), "tok-SYNTHETIC-PENDING");
        assert!(!log.contains("SYNTHETIC") && !log2.contains("SYNTHETIC"));
        // later restarts with leftover options just ask for them to be cleared
        let (st, _) = run(
            json!({"login_identity": "someone@example.test"}),
            &a,
            &s,
            &p,
        );
        assert_eq!(st, Step::LoggedIn);
        assert_eq!(a.transport.count("POST", "/2.2/login"), 1);
    }

    #[test]
    fn a_wrong_code_fails_and_stores_nothing() {
        let (a, s, p) = (api(401), Mem::default(), Mem::default());
        p.save(&Secret::new("tok-SYNTHETIC-PENDING")).unwrap();
        let (st, log) = run(json!({"login_code": "000000"}), &a, &s, &p);
        assert_eq!(st, Step::Failed);
        assert!(s.load().is_err());
        assert!(!log.contains("SYNTHETIC"));
    }

    #[test]
    fn a_dead_session_can_log_in_again() {
        let f = Fake::default();
        f.on(
            "GET",
            "/2.2/account",
            401,
            r#"{"meta":{"code":401,"error":"error.session.invalid"}}"#,
        );
        f.on(
            "POST",
            "/2.2/login",
            200,
            r#"{"meta":{"code":200},"data":{"user_token":"tok-SYNTHETIC-NEW"}}"#,
        );
        f.on(
            "POST",
            "/2.2/login/verify",
            200,
            r#"{"meta":{"code":200},"data":{}}"#,
        );
        let a = Eero::new(f);
        let (s, p) = (Mem::default(), Mem::default());
        s.save(&Secret::new("tok-SYNTHETIC-DEAD")).unwrap();
        let id = json!({"login_identity": "someone@example.test"});
        assert_eq!(run(id, &a, &s, &p).0, Step::CodeSent);
        let (st, log) = run(
            json!({"login_identity": "someone@example.test", "login_code": "123456"}),
            &a,
            &s,
            &p,
        );
        assert_eq!(st, Step::LoggedIn);
        assert_eq!(s.load().unwrap().expose(), "tok-SYNTHETIC-NEW");
        assert!(!log.contains("SYNTHETIC") && !log.contains("someone"));
    }

    #[test]
    fn an_unreachable_cloud_leaves_the_options_alone() {
        let f = Fake::default(); // no routes: every request is a network error
        let a = Eero::new(f);
        let (s, p) = (Mem::default(), Mem::default());
        s.save(&Secret::new("tok-SYNTHETIC")).unwrap();
        let id = json!({"login_identity": "someone@example.test"});
        assert_eq!(run(id, &a, &s, &p).0, Step::None);
        assert_eq!(a.transport.count("POST", "/2.2/login"), 0);
    }

    #[test]
    fn a_rejected_code_lets_the_next_start_ask_for_a_new_one() {
        let (a, s, p) = (api(401), Mem::default(), Mem::default());
        let id = json!({"login_identity": "someone@example.test"});
        assert_eq!(run(id.clone(), &a, &s, &p).0, Step::CodeSent);
        let both = json!({"login_identity": "someone@example.test", "login_code": "000000"});
        assert_eq!(run(both, &a, &s, &p).0, Step::Failed);
        // the run script cleared login_code; identity is still set
        assert_eq!(run(id, &a, &s, &p).0, Step::CodeSent);
        assert_eq!(a.transport.count("POST", "/2.2/login"), 2);
        // a stale code with nothing pending never reaches eero
        let before = a.transport.count("POST", "/2.2/login/verify");
        let p2 = Mem::default();
        p2.save(&Secret::new("used")).unwrap();
        assert_eq!(
            run(json!({"login_code": "123456"}), &a, &s, &p2).0,
            Step::Failed
        );
        assert_eq!(a.transport.count("POST", "/2.2/login/verify"), before);
    }

    #[test]
    fn a_code_without_a_request_and_bad_input_fail_before_the_network() {
        let (a, s, p) = (api(200), Mem::default(), Mem::default());
        assert_eq!(
            run(json!({"login_code": "123456"}), &a, &s, &p).0,
            Step::Failed
        );
        assert_eq!(
            run(json!({"login_identity": "hello"}), &a, &s, &p).0,
            Step::Failed
        );
        assert!(a.transport.seen.lock().unwrap().is_empty());
    }

    #[test]
    fn the_phone_is_sent_in_eeros_format_and_the_reply_is_logged() {
        let (a, s, p) = (api(200), Mem::default(), Mem::default());
        let (st, log) = run(json!({"login_identity": "+1 (555) 555-0123"}), &a, &s, &p);
        assert_eq!(st, Step::CodeSent);
        let seen = a.transport.seen.lock().unwrap();
        let r = seen.iter().find(|r| r.path == "/2.2/login").unwrap();
        assert_eq!(r.body.as_deref(), Some(r#"{"login":"+15555550123"}"#));
        assert!(
            log.contains("HTTP 200") && log.contains("user_token"),
            "{log}"
        );
        assert!(!log.contains("SYNTHETIC") && !log.contains("5555"), "{log}");
    }

    #[test]
    fn an_unknown_identity_is_said_clearly_and_no_code_is_claimed() {
        let f = Fake::default();
        f.on(
            "POST",
            "/2.2/login",
            404,
            r#"{"meta":{"code":404,"error":"error.login.unknown"}}"#,
        );
        let (a, s, p) = (Eero::new(f), Mem::default(), Mem::default());
        let (st, log) = run(json!({"login_identity": "+15555550123"}), &a, &s, &p);
        assert_eq!(st, Step::Failed);
        assert!(
            log.contains("404") && log.contains("does not recognise"),
            "{log}"
        );
        assert!(
            !log.contains("is sending a code") && !log.contains("5555"),
            "{log}"
        );
        assert!(p.load().is_err());
    }

    #[test]
    fn changing_the_identity_starts_a_new_login() {
        let (a, s, p) = (api(200), Mem::default(), Mem::default());
        let one = json!({"login_identity": "someone@example.test"});
        assert_eq!(run(one.clone(), &a, &s, &p).0, Step::CodeSent);
        assert_eq!(run(one, &a, &s, &p).0, Step::Waiting);
        let two = json!({"login_identity": "+15555550123"});
        let (st, log) = run(two.clone(), &a, &s, &p);
        assert_eq!(st, Step::CodeSent, "{log}");
        assert_eq!(a.transport.count("POST", "/2.2/login"), 2);
        assert_eq!(run(two, &a, &s, &p).0, Step::Waiting);
        // the identity is never in the stored pending login, only its hash
        let stored = p.load().unwrap();
        assert!(!stored.expose().contains("5555"));
        assert!(stored.expose().ends_with(&identity_hash("+15555550123")));
    }

    #[test]
    fn a_code_for_a_changed_identity_is_not_sent_to_eero() {
        let (a, s, p) = (api(200), Mem::default(), Mem::default());
        run(
            json!({"login_identity": "someone@example.test"}),
            &a,
            &s,
            &p,
        );
        let (st, _) = run(
            json!({"login_identity": "+15555550123", "login_code": "123456"}),
            &a,
            &s,
            &p,
        );
        assert_eq!(st, Step::Failed);
        assert_eq!(a.transport.count("POST", "/2.2/login/verify"), 0);
    }

    #[test]
    fn identity_hash_is_stable_and_format_blind() {
        assert_eq!(
            identity_hash("+1 (555) 555-0123"),
            identity_hash("+15555550123")
        );
        assert_eq!(identity_hash("A@B.test"), identity_hash("a@b.test"));
        assert_ne!(identity_hash("a@b.test"), identity_hash("c@b.test"));
        assert_eq!(identity_hash("a@b.test").len(), 16);
    }
}
