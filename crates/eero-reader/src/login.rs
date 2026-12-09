//! `eero-reader login`: Flynn runs this himself. The phone or email and the
//! code come from stdin, the session token goes straight into the 0600 session
//! file. The token is never printed, logged or passed on a command line.

use crate::api::Eero;
use crate::http::Transport;
use crate::session::Store;
use std::io::{BufRead, Write};

fn ask(input: &mut dyn BufRead, out: &mut dyn Write, prompt: &str) -> Result<String, String> {
    let _ = write!(out, "{prompt}");
    let _ = out.flush();
    let mut line = String::new();
    let n = input
        .read_line(&mut line)
        .map_err(|e| format!("cannot read input ({:?})", e.kind()))?;
    if n == 0 {
        return Err("no input (stdin closed)".into());
    }
    Ok(line.trim().to_string())
}

/// Phone (with country code) or email: loose check only, eero decides.
fn plausible_login(s: &str) -> bool {
    if s.contains('@') {
        return s.len() >= 5 && !s.contains(char::is_whitespace);
    }
    let digits = s.chars().filter(char::is_ascii_digit).count();
    digits >= 7
        && s.chars()
            .all(|c| c.is_ascii_digit() || "+ -().".contains(c))
}

pub fn run<T: Transport, S: Store>(
    api: &Eero<T>,
    store: &S,
    where_saved: &str,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), String> {
    let _ = writeln!(
        out,
        "eero login. This talks to eero's cloud with your account.\n\
         Use the phone number (with country code, like +15555550123) or the\n\
         email of an eero admin. Amazon sign-in accounts do not work.\n"
    );
    let who = ask(input, out, "Phone or email: ")?;
    if !plausible_login(&who) {
        return Err("that does not look like a phone number or an email".into());
    }
    let (token, reply) = api
        .login_start_reply(&crate::addon::normalize_identity(&who))
        .map_err(|e| e.to_string())?;
    let _ = writeln!(
        out,
        "eero accepted the request (HTTP {}). It is sending you a code by SMS or email; if none arrives, eero may not know that phone number or email.",
        reply.status
    );
    let code = ask(input, out, "Verification code: ")?;
    if code.is_empty() || code.len() > 12 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("that does not look like a verification code".into());
    }
    api.login_verify(&token, &code).map_err(|e| e.to_string())?;
    store.save(&token)?;
    let _ = writeln!(
        out,
        "Logged in. The session is saved in {where_saved} (mode 0600)."
    );
    // A first read proves the session works; only counts are printed.
    match api.account(&token) {
        Ok(nets) => {
            let _ = writeln!(out, "The account has {} network(s).", nets.len());
        }
        Err(e) => {
            let _ = writeln!(out, "Saved, but a first read failed: {e}");
        }
    }
    let _ = writeln!(out, "Now start the service: systemctl restart eero-reader");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::Fake;
    use crate::session::mem::Mem;

    fn api() -> Eero<Fake> {
        let f = Fake::default();
        f.on(
            "POST",
            "/2.2/login",
            200,
            r#"{"meta":{"code":200},"data":{"user_token":"tok-SYNTHETIC-LOGIN"}}"#,
        );
        f.on(
            "POST",
            "/2.2/login/verify",
            200,
            r#"{"meta":{"code":200},"data":{}}"#,
        );
        f.on("GET", "/2.2/account", 200, r#"{"meta":{"code":200},"data":{"networks":{"data":[{"url":"/2.2/networks/1","name":"X"}]}}}"#);
        Eero::new(f)
    }

    #[test]
    fn happy_path_stores_the_token_and_prints_nothing_secret() {
        let api = api();
        let store = Mem::default();
        let mut out = Vec::new();
        let mut input: &[u8] = b"someone@example.test\n123456\n";
        run(&api, &store, "/x/eero-session", &mut input, &mut out).unwrap();
        assert_eq!(store.load().unwrap().expose(), "tok-SYNTHETIC-LOGIN");
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Logged in"));
        assert!(text.contains("1 network(s)"));
        assert!(!text.contains("SYNTHETIC"));
        // the code went to /login/verify with the token as the session cookie
        let seen = api.transport.seen.lock().unwrap();
        let v = seen.iter().find(|r| r.path == "/2.2/login/verify").unwrap();
        assert_eq!(v.body.as_deref(), Some(r#"{"code":"123456"}"#));
    }

    #[test]
    fn bad_input_stops_before_any_request() {
        for input in ["hello world\n", "\n", ""] {
            let api = api();
            let store = Mem::default();
            let mut out = Vec::new();
            let mut i = input.as_bytes();
            assert!(run(&api, &store, "p", &mut i, &mut out).is_err());
            assert!(api.transport.seen.lock().unwrap().is_empty());
            assert!(store.load().is_err());
        }
    }

    #[test]
    fn a_wrong_code_saves_nothing() {
        let f = Fake::default();
        f.on(
            "POST",
            "/2.2/login",
            200,
            r#"{"meta":{"code":200},"data":{"user_token":"tok-SYNTHETIC-LOGIN"}}"#,
        );
        f.on(
            "POST",
            "/2.2/login/verify",
            401,
            r#"{"meta":{"code":401,"error":"error.verification.invalid"}}"#,
        );
        let api = Eero::new(f);
        let store = Mem::default();
        let mut out = Vec::new();
        let mut i: &[u8] = b"+15555550123\n000000\n";
        let e = run(&api, &store, "p", &mut i, &mut out).unwrap_err();
        assert!(e.contains("401"));
        assert!(!e.contains("SYNTHETIC"));
        assert!(store.load().is_err());
    }

    #[test]
    fn plausibility() {
        assert!(plausible_login("+1 (555) 555-0123"));
        assert!(plausible_login("a@b.test"));
        assert!(!plausible_login("12"));
        assert!(!plausible_login("a b@c"));
    }
}
