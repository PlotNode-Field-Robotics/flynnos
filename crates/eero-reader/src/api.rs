//! eero's cloud API: the calls, the envelope and the session refresh. Read-only:
//! the only POSTs are the login steps and the token refresh.

use crate::http::{Request, Transport};
use crate::secret::Secret;
use crate::session::Store;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// Could not reach eero (timeout, DNS, TLS).
    Net(String),
    /// eero answered with an error. `error` is eero's `meta.error` text.
    Status { code: u16, error: String },
    /// The reply was not the JSON shape we expect.
    Parse(String),
    /// The session is dead and refresh did not help: Flynn must log in again.
    NeedsLogin,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Net(e) => write!(f, "cannot reach eero: {e}"),
            ApiError::Status { code, error } if error.is_empty() => write!(f, "eero said {code}"),
            ApiError::Status { code, error } => write!(f, "eero said {code} ({error})"),
            ApiError::Parse(e) => write!(f, "unexpected reply from eero: {e}"),
            ApiError::NeedsLogin => {
                write!(f, "the eero session has expired; run `eero-reader login`")
            }
        }
    }
}

impl ApiError {
    fn is_session(&self) -> bool {
        match self {
            ApiError::Status { code: 401, error } => {
                error.contains("session") || error.is_empty() || error.contains("auth")
            }
            _ => false,
        }
    }
}

/// A resource link from a reply (`/2.2/networks/123`) is only followed when it
/// is plain path text. It goes on a command line config, so be strict.
pub fn safe_link(link: &str) -> Option<&str> {
    let ok = link.starts_with("/2.")
        && link.len() < 200
        && !link.contains("..")
        && link
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_-.:".contains(c));
    ok.then_some(link)
}

/// The last number in a link (`/2.2/eeros/9` gives `9`).
pub fn id_from_link(link: &str) -> Option<String> {
    let last = link.trim_end_matches('/').rsplit('/').next()?;
    (!last.is_empty()).then(|| last.to_string())
}

/// What eero said about an accepted call. Safe to log: no values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    /// Names of the fields in eero's `data` object.
    pub fields: Vec<String>,
}

pub struct Eero<T: Transport> {
    pub transport: T,
}

impl<T: Transport> Eero<T> {
    pub fn new(transport: T) -> Self {
        Eero { transport }
    }

    fn call(
        &self,
        method: &'static str,
        path: &str,
        body: Option<Value>,
        session: Option<&Secret>,
    ) -> Result<Value, ApiError> {
        self.call_meta(method, path, body, session).map(|(d, _)| d)
    }

    /// Like `call`, and also what eero said about the call itself (status and
    /// the names of the reply fields, never their values).
    fn call_meta(
        &self,
        method: &'static str,
        path: &str,
        body: Option<Value>,
        session: Option<&Secret>,
    ) -> Result<(Value, Reply), ApiError> {
        let req = Request {
            method,
            path: path.to_string(),
            body: body.map(|b| b.to_string()),
            session: session.cloned(),
        };
        let resp = self.transport.send(&req).map_err(ApiError::Net)?;
        let v: Value = serde_json::from_str(&resp.body).unwrap_or(Value::Null);
        let meta_code = v
            .pointer("/meta/code")
            .and_then(Value::as_u64)
            .map(|c| c as u16);
        let code = meta_code.unwrap_or(resp.status);
        if resp.status >= 300 || !(200..300).contains(&code) {
            // eero's error keys look like `error.session.invalid`. Anything
            // else (free text that could echo a phone, email or code) is
            // dropped, so it never reaches a log; the status code stays.
            let error = v
                .pointer("/meta/error")
                .and_then(Value::as_str)
                .filter(|e| {
                    e.len() <= 80
                        && e.chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                })
                .unwrap_or("")
                .to_string();
            return Err(ApiError::Status {
                code: if resp.status >= 300 {
                    resp.status
                } else {
                    code
                },
                error,
            });
        }
        if v.is_null() {
            return Err(ApiError::Parse("not JSON".into()));
        }
        let data = v.get("data").cloned().unwrap_or(Value::Null);
        let mut fields: Vec<String> = data
            .as_object()
            .map(|o| {
                o.keys()
                    .filter(|k| {
                        k.len() <= 40 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    })
                    .take(12)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        fields.sort();
        Ok((
            data,
            Reply {
                status: code,
                fields,
            },
        ))
    }

    // Login: used only by `eero-reader login`.

    /// Step 1: eero sends a code to the phone or email. Returns the token that
    /// step 2 activates.
    pub fn login_start(&self, identifier: &str) -> Result<Secret, ApiError> {
        self.login_start_reply(identifier).map(|(t, _)| t)
    }

    /// Step 1 with what eero answered (status and field names only).
    pub fn login_start_reply(&self, identifier: &str) -> Result<(Secret, Reply), ApiError> {
        let (d, reply) = self.call_meta(
            "POST",
            "/2.2/login",
            Some(json!({ "login": identifier })),
            None,
        )?;
        d.get("user_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(|t| (Secret::new(t), reply))
            .ok_or_else(|| ApiError::Parse("no user_token in the login reply".into()))
    }

    /// Step 2: the code from the SMS or email.
    pub fn login_verify(&self, token: &Secret, code: &str) -> Result<(), ApiError> {
        self.call(
            "POST",
            "/2.2/login/verify",
            Some(json!({ "code": code })),
            Some(token),
        )
        .map(|_| ())
    }

    pub fn refresh(&self, token: &Secret) -> Result<Secret, ApiError> {
        let d = self.call("POST", "/2.2/login/refresh", None, Some(token))?;
        d.get("user_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(Secret::new)
            .ok_or_else(|| ApiError::Parse("no user_token in the refresh reply".into()))
    }

    // Reads.

    /// `(url, name)` of each network on the account.
    pub fn account(&self, token: &Secret) -> Result<Vec<(String, String)>, ApiError> {
        let d = self.call("GET", "/2.2/account", None, Some(token))?;
        let list = d
            .pointer("/networks/data")
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::Parse("no networks in the account".into()))?;
        Ok(list
            .iter()
            .filter_map(|n| {
                let url = n.get("url")?.as_str()?;
                let name = n.get("name").and_then(Value::as_str).unwrap_or("");
                Some((safe_link(url)?.to_string(), name.to_string()))
            })
            .collect())
    }

    pub fn get(&self, token: &Secret, link: &str) -> Result<Value, ApiError> {
        let path = safe_link(link).ok_or_else(|| ApiError::Parse("odd link in a reply".into()))?;
        self.call("GET", path, None, Some(token))
    }
}

/// An `Eero` plus the live session token, with refresh-on-401 and write-back.
pub struct Session<T: Transport, S: Store> {
    pub api: Eero<T>,
    store: S,
    token: Secret,
    /// What the token file was last seen to hold. It is older than `token`
    /// after a failed save.
    in_file: Secret,
}

impl<T: Transport, S: Store> std::fmt::Debug for Session<T, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("token", &self.token)
            .finish()
    }
}

impl<T: Transport, S: Store> Session<T, S> {
    pub fn open(api: Eero<T>, store: S) -> Result<Self, String> {
        let token = store.load()?;
        let in_file = token.clone();
        Ok(Session {
            api,
            store,
            token,
            in_file,
        })
    }

    /// Read the token file again (a new `login` may have written it).
    /// True when the file holds a different token than it did before, which
    /// then replaces the one in use. A file left old by a failed save is not
    /// taken back over the newer token in memory.
    pub fn reload(&mut self) -> Result<bool, String> {
        let t = self.store.load()?;
        if t == self.in_file {
            return Ok(false);
        }
        self.in_file = t.clone();
        let changed = t != self.token;
        self.token = t;
        Ok(changed)
    }

    /// Run `f`; on a session error refresh once, save the new token, retry.
    pub fn with_refresh<R>(
        &mut self,
        f: impl Fn(&Eero<T>, &Secret) -> Result<R, ApiError>,
    ) -> Result<R, ApiError> {
        match f(&self.api, &self.token) {
            Err(e) if e.is_session() => match self.api.refresh(&self.token) {
                Ok(new) => {
                    // eero has already replaced the old token: keep the new
                    // one even when it cannot be written down
                    self.token = new;
                    let saved = self.store.save(&self.token);
                    // after a failed save, whatever the file holds is stale
                    match &saved {
                        Ok(()) => self.in_file = self.token.clone(),
                        Err(_) => {
                            if let Ok(left) = self.store.load() {
                                self.in_file = left;
                            }
                        }
                    }
                    if let Err(e) = saved {
                        crate::log::warn(&format!(
                            "{e}; the new eero token is kept in memory only, a restart needs a new login"
                        ));
                    }
                    f(&self.api, &self.token).map_err(|e| {
                        if e.is_session() {
                            ApiError::NeedsLogin
                        } else {
                            e
                        }
                    })
                }
                Err(e) if e.is_session() => Err(ApiError::NeedsLogin),
                // 4xx on refresh (the token is rejected) also means log in again
                Err(ApiError::Status {
                    code: 400..=403, ..
                }) => Err(ApiError::NeedsLogin),
                Err(e) => Err(e),
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::Fake;
    use crate::session::mem::Mem;

    const OK_ACCOUNT: &str = r#"{"meta":{"code":200},"data":{"networks":{"data":[{"url":"/2.2/networks/1001","name":"Test Net"}]}}}"#;
    const EXPIRED: &str = r#"{"meta":{"code":401,"error":"error.session.refresh"}}"#;

    fn session(f: Fake) -> Session<Fake, Mem> {
        let m = Mem::default();
        m.save(&Secret::new("tok-OLD-SYNTHETIC")).unwrap();
        Session::open(Eero::new(f), m).unwrap()
    }

    #[test]
    fn login_flow_shapes() {
        let f = Fake::default();
        f.on(
            "POST",
            "/2.2/login",
            200,
            r#"{"meta":{"code":200},"data":{"user_token":"tok-NEW-SYNTHETIC"}}"#,
        );
        f.on(
            "POST",
            "/2.2/login/verify",
            200,
            r#"{"meta":{"code":200},"data":{}}"#,
        );
        let api = Eero::new(f);
        let t = api.login_start("someone@example.test").unwrap();
        assert_eq!(t.expose(), "tok-NEW-SYNTHETIC");
        api.login_verify(&t, "000000").unwrap();
        let seen = api.transport.seen.lock().unwrap();
        assert_eq!(
            seen[0].body.as_deref(),
            Some(r#"{"login":"someone@example.test"}"#)
        );
        assert!(seen[0].session.is_none());
        assert_eq!(seen[1].body.as_deref(), Some(r#"{"code":"000000"}"#));
        assert_eq!(
            seen[1].session.as_ref().unwrap().expose(),
            "tok-NEW-SYNTHETIC"
        );
    }

    #[test]
    fn account_lists_networks() {
        let f = Fake::default();
        f.on("GET", "/2.2/account", 200, OK_ACCOUNT);
        let mut s = session(f);
        let n = s.with_refresh(|a, t| a.account(t)).unwrap();
        assert_eq!(
            n,
            vec![("/2.2/networks/1001".to_string(), "Test Net".to_string())]
        );
    }

    #[test]
    fn refreshes_once_saves_the_new_token_and_retries() {
        let f = Fake::default();
        f.on("GET", "/2.2/account", 401, EXPIRED);
        f.on("GET", "/2.2/account", 200, OK_ACCOUNT);
        f.on(
            "POST",
            "/2.2/login/refresh",
            200,
            r#"{"meta":{"code":200},"data":{"user_token":"tok-REFRESHED-SYNTHETIC"}}"#,
        );
        let mut s = session(f);
        assert!(s.with_refresh(|a, t| a.account(t)).is_ok());
        assert_eq!(s.api.transport.count("POST", "/2.2/login/refresh"), 1);
        assert_eq!(s.store.load().unwrap().expose(), "tok-REFRESHED-SYNTHETIC");
        // the retry used the new token
        let seen = s.api.transport.seen.lock().unwrap();
        assert_eq!(
            seen.last().unwrap().session.as_ref().unwrap().expose(),
            "tok-REFRESHED-SYNTHETIC"
        );
    }

    #[test]
    fn a_failed_save_keeps_the_new_token_in_use() {
        struct Full;
        impl Store for Full {
            fn load(&self) -> Result<Secret, String> {
                Ok(Secret::new("tok-OLD-SYNTHETIC"))
            }
            fn save(&self, _: &Secret) -> Result<(), String> {
                Err("disk full".into())
            }
        }
        let f = Fake::default();
        f.on("GET", "/2.2/account", 401, EXPIRED);
        f.on("GET", "/2.2/account", 200, OK_ACCOUNT);
        f.on(
            "POST",
            "/2.2/login/refresh",
            200,
            r#"{"meta":{"code":200},"data":{"user_token":"tok-REFRESHED-SYNTHETIC"}}"#,
        );
        let mut s = Session::open(Eero::new(f), Full).unwrap();
        assert!(s.with_refresh(|a, t| a.account(t)).is_ok());
        assert!(s.with_refresh(|a, t| a.account(t)).is_ok());
        let seen = s.api.transport.seen.lock().unwrap();
        assert_eq!(
            seen.last().unwrap().session.as_ref().unwrap().expose(),
            "tok-REFRESHED-SYNTHETIC"
        );
    }

    #[test]
    fn reload_after_a_failed_save_keeps_the_newer_token() {
        /// A file whose saves fail, leaving `leaves` in it when set.
        struct Stuck {
            file: std::sync::Mutex<Secret>,
            leaves: Option<&'static str>,
        }
        impl Store for Stuck {
            fn load(&self) -> Result<Secret, String> {
                Ok(self.file.lock().unwrap().clone())
            }
            fn save(&self, _: &Secret) -> Result<(), String> {
                if let Some(t) = self.leaves {
                    *self.file.lock().unwrap() = Secret::new(t);
                }
                Err("disk full".into())
            }
        }
        // the old token stays, or a cut-off write leaves a mangled one
        for leaves in [None, Some("tok-HALF-SYNTHETIC")] {
            let f = Fake::default();
            f.on("GET", "/2.2/account", 401, EXPIRED);
            f.on("GET", "/2.2/account", 200, OK_ACCOUNT);
            f.on(
                "POST",
                "/2.2/login/refresh",
                200,
                r#"{"meta":{"code":200},"data":{"user_token":"tok-REFRESHED-SYNTHETIC"}}"#,
            );
            let store = Stuck {
                file: std::sync::Mutex::new(Secret::new("tok-OLD-SYNTHETIC")),
                leaves,
            };
            let mut s = Session::open(Eero::new(f), store).unwrap();
            assert!(s.with_refresh(|a, t| a.account(t)).is_ok());
            assert!(!s.reload().unwrap());
            assert_eq!(s.token.expose(), "tok-REFRESHED-SYNTHETIC");
            // a new login writing the file is still picked up
            *s.store.file.lock().unwrap() = Secret::new("tok-LOGIN-SYNTHETIC");
            assert!(s.reload().unwrap());
            assert_eq!(s.token.expose(), "tok-LOGIN-SYNTHETIC");
        }
    }

    #[test]
    fn a_dead_session_asks_for_login_and_never_loops() {
        let f = Fake::default();
        f.on("GET", "/2.2/account", 401, EXPIRED);
        f.on(
            "POST",
            "/2.2/login/refresh",
            401,
            r#"{"meta":{"code":401,"error":"error.session.invalid"}}"#,
        );
        let mut s = session(f);
        assert_eq!(
            s.with_refresh(|a, t| a.account(t)).unwrap_err(),
            ApiError::NeedsLogin
        );
        assert_eq!(s.api.transport.count("POST", "/2.2/login/refresh"), 1);
    }

    #[test]
    fn reload_says_whether_the_token_changed() {
        let mut s = session(Fake::default());
        assert!(!s.reload().unwrap());
        s.store.save(&Secret::new("tok-NEW-SYNTHETIC")).unwrap();
        assert!(s.reload().unwrap());
        assert!(!s.reload().unwrap());
    }

    #[test]
    fn server_errors_are_plain_errors_not_login_requests() {
        let f = Fake::default();
        f.on("GET", "/2.2/account", 503, "<html>down</html>");
        let mut s = session(f);
        let e = s.with_refresh(|a, t| a.account(t)).unwrap_err();
        assert!(matches!(e, ApiError::Status { code: 503, .. }));
        assert_eq!(s.api.transport.count("POST", "/2.2/login/refresh"), 0);
    }

    #[test]
    fn errors_and_debug_never_show_the_token() {
        let f = Fake::default();
        f.on("GET", "/2.2/account", 500, "tok-OLD-SYNTHETIC in a body");
        let mut s = session(f);
        let e = s.with_refresh(|a, t| a.account(t)).unwrap_err();
        assert!(!e.to_string().contains("SYNTHETIC") && !format!("{e:?}").contains("SYNTHETIC"));
        assert!(!format!("{s:?}").contains("SYNTHETIC"));
        assert!(format!("{s:?}").contains("<hidden>"));
    }

    #[test]
    fn eero_error_text_is_reduced_to_a_key() {
        let f = Fake::default();
        f.on(
            "POST",
            "/2.2/login",
            400,
            r#"{"meta":{"code":400,"error":"error.login.invalid: someone@example.test +15555550123"}}"#,
        );
        let e = Eero::new(f).login_start("x").unwrap_err().to_string();
        assert!(!e.contains("someone") && !e.contains("5555"), "{e}");
        assert!(e.contains("400"), "{e}");
    }

    #[test]
    fn links_are_checked() {
        assert_eq!(safe_link("/2.2/networks/12"), Some("/2.2/networks/12"));
        for bad in [
            "http://evil.test/2.2/x",
            "/2.2/a b",
            "/2.2/../x",
            "/2.2/a\"b",
            "/3/x",
        ] {
            assert_eq!(safe_link(bad), None, "{bad}");
        }
        assert_eq!(id_from_link("/2.2/eeros/77"), Some("77".into()));
    }
}
