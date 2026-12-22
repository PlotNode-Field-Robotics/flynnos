//! The consent page and error pages: static HTML, every echoed value
//! escaped, no scripts, no frames, nothing cached.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use flynnos_auth::engine::ConsentView;

/// HTML-escape text for an element body or a quoted attribute.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c if c.is_control() => o.push('\u{FFFD}'),
            c => o.push(c),
        }
    }
    o
}

/// No `form-action`: it would block the redirect back to the client in some
/// browsers. No scripts at all.
const CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";

fn html(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;max-width:34em;margin:2em auto;padding:0 1em}\
.warn{border:2px solid #b00;padding:.6em;font-weight:bold}\
.danger{border:2px solid #b00;padding:.4em}\
.msg{background:#fee;padding:.4em}code{font-size:1.1em}label{display:block;margin:.3em 0}";

fn shell(title: &str, inner: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<meta name=\"referrer\" content=\"same-origin\"><title>{}</title><style>{STYLE}</style></head>\
<body>{inner}</body></html>",
        esc(title)
    )
}

pub fn error(status: StatusCode, msg: &str) -> Response {
    html(
        status,
        shell("FlynnOS", &format!("<h1>FlynnOS</h1><p>{}</p>", esc(msg))),
    )
}

/// What a scope allows, in plain words. `None`: no words for it, so the page
/// must not offer it.
fn describe(scope: &str) -> Option<&'static str> {
    use flynnos_auth::scope as s;
    Some(match scope {
        s::READ => "read everything (find, get, history, plan)",
        s::WRITE => "write as an agent (apply, claim, release, comment, upload files); never owner",
        s::DEVICES_READ => "see your home machines and devices, and read their state",
        s::DEVICES_WRITE => {
            "change things at home: Home Assistant (lights, automations and the rest), the TV, device settings"
        }
        s::DEVICES_SHELL => {
            "run any command, as administrator, on every one of your home machines; copy files to and from them"
        }
        _ => return None,
    })
}

/// The consent page: the warning, who is asking, the access levels, the
/// label, the PIN.
pub fn consent(
    v: &ConsentView,
    message: Option<&str>,
    zone: &flynnos_platform::HomeZone,
) -> Response {
    let mut boxes = String::new();
    for s in v.choices.iter() {
        let checked = if v.preselect.contains(s) {
            " checked"
        } else {
            ""
        };
        let Some(what) = describe(s) else {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!(
                    "this app may ask for {s}, which this page cannot explain, so it cannot be approved here"
                ),
            );
        };
        let (class, danger) = if s == flynnos_auth::scope::DEVICES_SHELL {
            (" class=\"danger\"", "<strong>Dangerous:</strong> ")
        } else {
            ("", "")
        };
        boxes.push_str(&format!(
            "<label{class}><input type=\"checkbox\" name=\"scope\" value=\"{0}\"{checked}> <code>{0}</code> {danger}{1}</label>",
            esc(s),
            esc(what)
        ));
    }
    let msg = message
        .map(|m| format!("<p class=\"msg\">{}</p>", esc(m)))
        .unwrap_or_default();
    let body = if v.locally_approved {
        format!(
            "<h1>Connect {name} to FlynnOS</h1>{msg}<p>Request <code>{disp}</code> was approved on ARCADE.</p>\
<form method=\"post\" action=\"/authorize/confirm\">\
<input type=\"hidden\" name=\"id\" value=\"{id}\">\
<button name=\"decision\" value=\"approve\">Continue</button> \
<button name=\"decision\" value=\"deny\">Deny</button></form>",
            name = esc(&v.client_name),
            disp = esc(&v.display),
            id = esc(&v.id),
        )
    } else {
        let locked = if v.pin_locked {
            "<p class=\"msg\">The owner PIN is locked. Unlock it on ARCADE with <code>flynnosd grants unlock</code>, \
or approve this request there with <code>flynnosd grants approve</code>.</p>"
        } else {
            ""
        };
        format!(
            "<h1>Connect {name} to FlynnOS</h1>\
<p class=\"warn\">Approve only if you just clicked Connect in {name} yourself. \
If someone sent you this link, close it.</p>{msg}{locked}\
<p>Request <code>{disp}</code>, opened {when}.<br>App: {name} (<code>{cid}</code>)<br>\
Sends you back to: <code>{host}</code><br>The app asked for: <code>{asked}</code></p>\
<form method=\"post\" action=\"/authorize/confirm\" autocomplete=\"off\">\
<input type=\"hidden\" name=\"id\" value=\"{id}\">\
<fieldset><legend>Access for this app</legend>{boxes}</fieldset>\
<label>Label (to tell two connections of this app apart) \
<input name=\"label\" value=\"main\" maxlength=\"16\" pattern=\"[a-z0-9][a-z0-9-]{{0,15}}\"></label>\
<label>Owner PIN <input type=\"password\" name=\"pin\" autocomplete=\"off\" maxlength=\"128\"></label>\
<p>{tries} tries left for this request.</p>\
<button name=\"decision\" value=\"approve\">Approve</button> \
<button name=\"decision\" value=\"deny\">Deny</button></form>",
            name = esc(&v.client_name),
            cid = esc(&v.client_id),
            disp = esc(&v.display),
            when = esc(&zone.format(v.created)),
            host = esc(&v.redirect_host),
            asked = esc(&v.requested.to_string()),
            id = esc(&v.id),
            tries = v.tries_left,
        )
    };
    html(StatusCode::OK, shell("Connect to FlynnOS", &body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(
            esc("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        assert_eq!(esc("a\u{1b}b"), "a\u{FFFD}b");
    }

    async fn consent_with(choices: &str) -> (StatusCode, String) {
        let choices = flynnos_auth::ScopeSet::parse(choices).unwrap();
        let v = ConsentView {
            id: "id-1".into(),
            display: "K7Q-4MD".into(),
            created: 1_000_000,
            client_id: "https://app.example/client.json".into(),
            client_name: "App".into(),
            redirect_host: "app.example".into(),
            requested: choices.clone(),
            preselect: choices.clone(),
            choices,
            tries_left: 5,
            locally_approved: false,
            pin_locked: false,
        };
        let r = consent(&v, None, &flynnos_platform::HomeZone::default());
        let status = r.status();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8(b.to_vec()).unwrap())
    }

    /// FT-1512: no bare checkbox, and the shell one stands out.
    #[tokio::test]
    async fn every_scope_on_the_page_says_what_it_allows() {
        let all = "flynnos:read flynnos:write devices:read devices:write devices:shell";
        let (status, body) = consent_with(all).await;
        assert_eq!(status, StatusCode::OK);
        for s in all.split(' ') {
            let (_, rest) = body.split_once(&format!("<code>{s}</code> ")).unwrap();
            let (what, _) = rest.split_once("</label>").unwrap();
            assert!(what.trim().len() > 10, "{s}: {what:?}");
            assert_eq!(what.contains("Dangerous"), s == "devices:shell", "{s}");
        }
        assert_eq!(body.matches("<label class=\"danger\">").count(), 1);
    }

    /// FT-1512: a scope with no words is an error page, never an empty label.
    #[tokio::test]
    async fn a_scope_with_no_words_is_not_offered() {
        let (status, body) = consent_with("flynnos:read tickets:read").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            body.contains("tickets:read") && !body.contains("checkbox"),
            "{body}"
        );
    }
}
