//! The HTTPS layer. eero's cloud is HTTPS only, and FlynnOS service crates
//! carry no TLS stack (no C, no openssl, no ring). So the real transport drives
//! the system `curl` and nothing else: the request (URL, headers, the session
//! cookie, the body) goes to curl on **stdin** as a config file, never on the
//! command line, so the token is not visible in `ps` or `/proc/*/cmdline`.
//!
//! Everything above this file talks to the [`Transport`] trait, which tests
//! replace with a fake. The token is never logged here.

use crate::secret::Secret;
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: &'static str,
    /// Absolute path on the API host, for example `/2.2/account`.
    pub path: String,
    /// JSON body for POST.
    pub body: Option<String>,
    /// Sent as `Cookie: s=<token>`.
    pub session: Option<Secret>,
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

pub trait Transport {
    /// Err carries a short reason with no secret in it.
    fn send(&self, req: &Request) -> Result<Response, String>;
}

pub const USER_AGENT: &str = "flynnos-eero-reader/0.1";

pub struct Curl {
    base: String,
    curl: String,
    timeout_s: u64,
}

impl Curl {
    /// `base` must be `https://host` with no trailing slash.
    pub fn new(base: &str, curl: &str, timeout_s: u64) -> Result<Curl, String> {
        let base = base.trim_end_matches('/');
        if !base.starts_with("https://") {
            return Err("the eero base URL must start with https://".into());
        }
        Ok(Curl {
            base: base.to_string(),
            curl: curl.to_string(),
            timeout_s,
        })
    }
}

/// Quote a value for a curl config file (`-K`). Control characters become
/// escapes, so a value can never end its line and start another option.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                // no other control characters are ever valid here
                out.push('?');
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The curl config for one request.
pub fn curl_config(base: &str, timeout_s: u64, req: &Request) -> String {
    let mut c = String::new();
    c.push_str("silent\nshow-error\n");
    c.push_str("proto = \"=https\"\ntlsv1.2\n");
    c.push_str(&format!("max-time = {timeout_s}\nconnect-timeout = 10\n"));
    c.push_str("max-filesize = 8388608\n");
    c.push_str(&format!("user-agent = {}\n", quote(USER_AGENT)));
    c.push_str(&format!(
        "url = {}\n",
        quote(&format!("{base}{}", req.path))
    ));
    c.push_str(&format!("request = {}\n", quote(req.method)));
    c.push_str("header = \"Accept: application/json\"\n");
    if let Some(s) = &req.session {
        c.push_str(&format!(
            "header = {}\n",
            quote(&format!("Cookie: s={}", s.expose()))
        ));
    }
    if let Some(b) = &req.body {
        c.push_str("header = \"Content-Type: application/json\"\n");
        c.push_str(&format!("data-raw = {}\n", quote(b)));
    }
    c.push_str("write-out = \"\\n%{http_code}\"\n");
    c
}

/// Split curl's output (`<body>\n<status>`).
pub fn split_output(out: &str) -> Result<Response, String> {
    let (body, code) = out.rsplit_once('\n').ok_or("no status from curl")?;
    let status: u16 = code.trim().parse().map_err(|_| "no status from curl")?;
    Ok(Response {
        status,
        body: body.to_string(),
    })
}

impl Transport for Curl {
    fn send(&self, req: &Request) -> Result<Response, String> {
        if !req.path.starts_with('/') {
            return Err("bad request path".into());
        }
        let config = curl_config(&self.base, self.timeout_s, req);
        let mut child = Command::new(&self.curl)
            // -q first: ignore any ~/.curlrc that could add proxies or logging.
            .args(["-q", "-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot run curl ({:?})", e.kind()))?;
        {
            let mut stdin = child.stdin.take().ok_or("curl stdin missing")?;
            stdin
                .write_all(config.as_bytes())
                .map_err(|e| format!("cannot talk to curl ({:?})", e.kind()))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("curl failed ({:?})", e.kind()))?;
        if !out.status.success() {
            // curl's own messages are dropped (stderr is null); the exit code
            // is enough: 6 DNS, 7 connect, 28 timeout, 35/60 TLS.
            return Err(format!(
                "curl failed (exit {})",
                out.status.code().unwrap_or(-1)
            ));
        }
        split_output(&String::from_utf8_lossy(&out.stdout))
    }
}

#[cfg(test)]
pub mod fake {
    //! A scripted transport for tests: replies by `METHOD path`.
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct Fake {
        pub routes: Mutex<HashMap<String, Vec<Response>>>,
        pub seen: Mutex<Vec<Request>>,
    }

    impl Fake {
        pub fn on(&self, method: &str, path: &str, status: u16, body: &str) {
            self.routes
                .lock()
                .unwrap()
                .entry(format!("{method} {path}"))
                .or_default()
                .push(Response {
                    status,
                    body: body.to_string(),
                });
        }
        pub fn count(&self, method: &str, path: &str) -> usize {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.method == method && r.path == path)
                .count()
        }
    }

    impl Transport for Fake {
        fn send(&self, req: &Request) -> Result<Response, String> {
            self.seen.lock().unwrap().push(req.clone());
            let key = format!("{} {}", req.method, req.path);
            let mut routes = self.routes.lock().unwrap();
            match routes.get_mut(&key) {
                Some(v) if v.len() > 1 => Ok(v.remove(0)),
                Some(v) if v.len() == 1 => Ok(v[0].clone()),
                _ => Err(format!("no fake route for {key}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_cannot_break_out_of_a_line() {
        assert_eq!(quote("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        assert!(!quote("x\r\ny\0z").contains('\n'));
    }

    #[test]
    fn config_carries_the_cookie_on_stdin_text_only() {
        let req = Request {
            method: "POST",
            path: "/2.2/login/verify".into(),
            body: Some("{\"code\":\"123456\"}".into()),
            session: Some(Secret::new("tok-SYNTHETIC")),
        };
        let c = curl_config("https://api.example.test", 20, &req);
        assert!(c.contains("url = \"https://api.example.test/2.2/login/verify\""));
        assert!(c.contains("header = \"Cookie: s=tok-SYNTHETIC\""));
        assert!(c.contains("data-raw = \"{\\\"code\\\":\\\"123456\\\"}\""));
        assert!(c.contains("proto = \"=https\""));
        // the Debug of a request never shows the token
        assert!(!format!("{req:?}").contains("SYNTHETIC"));
    }

    #[test]
    fn a_hostile_token_cannot_add_curl_options() {
        let req = Request {
            method: "GET",
            path: "/2.2/account".into(),
            body: None,
            session: Some(Secret::new("x\"\noutput = \"/etc/passwd")),
        };
        let c = curl_config("https://api.example.test", 20, &req);
        assert!(!c.lines().any(|l| l.starts_with("output")));
    }

    /// Runs the real curl against a closed local port: proves curl accepts the
    /// config text (a syntax error would be exit 2, not 7) and that the
    /// failure message carries no secret. No network leaves this machine.
    #[test]
    fn real_curl_accepts_the_config_and_reports_a_refused_connection() {
        let t = Curl::new("https://127.0.0.1:9", "curl", 5).unwrap();
        let req = Request {
            method: "POST",
            path: "/2.2/login".into(),
            body: Some("{\"login\":\"x\"}".into()),
            session: Some(Secret::new("tok-SYNTHETIC")),
        };
        match t.send(&req) {
            Err(e) => {
                assert!(e.contains("exit 7"), "{e}");
                assert!(!e.contains("SYNTHETIC"));
            }
            Ok(r) => panic!("unexpected reply {}", r.status),
        }
    }

    #[test]
    fn output_is_split() {
        let r = split_output("{\"a\":1}\n200").unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "{\"a\":1}"));
        assert!(split_output("nothing").is_err());
    }

    #[test]
    fn only_https_bases() {
        assert!(Curl::new("http://x.test", "curl", 5).is_err());
        assert!(Curl::new("https://x.test/", "curl", 5).is_ok());
    }
}
