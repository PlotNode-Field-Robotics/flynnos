//! The setup line of a new device (HydraP0id, FT-730, FT-731).
//!
//! * `GET /api/v1/setup`: the setup script. It holds FlynnOS's *public* key
//!   and this host's name, nothing secret.
//! * `GET /api/v1/setup/card?name=...&job=...`: the first-start file of a
//!   fresh Raspberry Pi's SD card, which runs the same script.
//! * `POST /api/v1/setup/join`: the script's last step. It puts the device on
//!   the list as `waiting`; nothing reaches a waiting device.
//!
//! These have no sign-in: the device has nobody signed in. So they answer
//! only what may be public on the home network, and the one write can only
//! add a waiting row, a few at a time. A browser is refused on the write
//! (it always says where a page came from; `curl` never does), so no web
//! page can use a visitor's browser to add one.

use crate::routes::ApiState;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, Method, StatusCode, header};

/// The most a device says about itself, in bytes.
const MAX_JOIN: usize = 8 * 1024;

/// What the service supplies. Blocking is allowed: it runs off the runtime.
pub trait SetupDesk: Send + Sync + 'static {
    /// The script, for a device that reached us at `origin`.
    fn script(&self, origin: &str) -> Result<String, String>;
    /// The SD card's first-start file.
    fn card(&self, origin: &str, form: &[(String, String)]) -> Result<String, String>;
    /// Put a device on the list; the words it prints, or why not.
    fn join(&self, form: &[(String, String)]) -> Result<String, String>;
}

/// The path prefix whose POST skips the Portal page's origin rule.
pub(crate) const JOIN: &str = "/api/v1/setup/join";

fn text(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

/// `a=b&c=d` with percent-encoding and `+` for a space.
fn form(s: &str) -> Option<Vec<(String, String)>> {
    let word = |w: &str| crate::upload::percent_decode(&w.replace('+', "%20"));
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((word(k)?, word(v)?))
        })
        .collect()
}

pub(crate) async fn setup(State(s): State<ApiState>, req: Request) -> Response {
    let Some(desk) = s.setup.clone() else {
        return text(StatusCode::NOT_FOUND, "setup is not on here\n".into());
    };
    let (parts, body) = req.into_parts();
    // the guard already checked the name against the allowlist
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let origin = format!("https://{host}");
    let run: Box<dyn FnOnce() -> Result<String, String> + Send> =
        match (&parts.method, parts.uri.path()) {
            (&Method::GET, "/api/v1/setup") => Box::new(move || desk.script(&origin)),
            (&Method::GET, "/api/v1/setup/card") => {
                let Some(f) = form(parts.uri.query().unwrap_or("")) else {
                    return text(StatusCode::BAD_REQUEST, "unreadable question\n".into());
                };
                Box::new(move || desk.card(&origin, &f))
            }
            (&Method::POST, JOIN) => {
                if ["origin", "sec-fetch-site", "cookie"]
                    .iter()
                    .any(|h| parts.headers.contains_key(*h))
                {
                    return text(StatusCode::FORBIDDEN, "not from a browser\n".into());
                }
                let Ok(b) = to_bytes(body, MAX_JOIN).await else {
                    return text(StatusCode::PAYLOAD_TOO_LARGE, "too much\n".into());
                };
                let Some(f) = std::str::from_utf8(&b).ok().and_then(form) else {
                    return text(StatusCode::BAD_REQUEST, "unreadable form\n".into());
                };
                Box::new(move || desk.join(&f))
            }
            _ => return text(StatusCode::NOT_FOUND, "no such step\n".into()),
        };
    match tokio::task::spawn_blocking(run).await {
        Ok(Ok(t)) => text(StatusCode::OK, t),
        Ok(Err(e)) => text(StatusCode::UNPROCESSABLE_ENTITY, format!("{e}\n")),
        Err(_) => text(StatusCode::INTERNAL_SERVER_ERROR, "that failed\n".into()),
    }
}
