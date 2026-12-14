//! The cockpit: one `ui://` resource, a compact read-only card of the
//! brief (FT-209), for hosts that declare the MCP Apps extension.
//!
//! Spec: MCP Apps (SEP-1865, status Stable, revision 2026-01-26; the
//! `ext-apps` repository, `specification/2026-01-26/apps.mdx`):
//! - the client declares `capabilities.extensions["io.modelcontextprotocol/ui"]`
//!   with a `mimeTypes` list that holds `text/html;profile=mcp-app`;
//! - a tool names its view in `_meta.ui.resourceUri` (a `ui://` URI the host
//!   fetches with `resources/read`); `_meta.ui.visibility` says who may call
//!   the tool (`model`, `app`);
//! - the resource is `text/html;profile=mcp-app`; its `_meta.ui.csp` lists
//!   the origins the view may load (`connectDomains`, `resourceDomains`,
//!   `frameDomains`, `baseUriDomains`), and the host runs the view in a
//!   sandboxed iframe (default CSP: no network at all);
//! - the view speaks JSON-RPC over `postMessage`: `ui/initialize`, then the
//!   host sends `ui/notifications/tool-result` with the tool's result.
//!
//! The extension is negotiated per client through the capability above, and
//! this server serves it on both revisions it speaks (2025-11-25
//! `initialize`, 2026-07-28 per-request `_meta`), so a client that does not
//! declare it sees exactly what it saw before.
//!
//! The view, declared once: it never calls a tool, write or read (the link
//! on `brief` says `visibility: ["model"]`, so a host refuses an app call to
//! it too). It only renders the `structuredContent` of the `brief` result the
//! host hands it, as text (`textContent`, never `innerHTML`), loads nothing
//! from outside (CSP `default-src 'none'`, `connect-src 'none'`), and builds
//! its Portal links only from the one Portal origin the owner configured
//! (`[sextant].portal_origin`, owner config) and fixed paths; with none set it shows no links.

use rmcp::model::{ClientCapabilities, MetaObject, Resource, ResourceContents, Tool};
use serde_json::{Value, json};

/// The extension's identifier in `capabilities.extensions`.
pub const EXTENSION_ID: &str = "io.modelcontextprotocol/ui";
/// The MIME type of a view.
pub const MIME: &str = "text/html;profile=mcp-app";
/// The one view.
pub const COCKPIT_URI: &str = "ui://flynnos/cockpit";

/// The address handed out for the view: [`COCKPIT_URI`] plus a mark made from
/// the page itself, without the configured Portal origin. A host may keep a
/// page it has read; a changed page has a new address, so the old copy is
/// not shown (FT-738).
pub fn cockpit_uri() -> &'static str {
    static URI: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let sum = disc_sha256::sha256(cockpit_html(None).as_bytes());
        let mark: String = sum[..4].iter().map(|b| format!("{b:02x}")).collect();
        format!("{COCKPIT_URI}/{mark}")
    });
    &URI
}

/// Is `uri` the view? An address from before the page last changed still
/// opens it, as it is now.
pub fn is_cockpit(uri: &str) -> bool {
    uri.strip_prefix(COCKPIT_URI).is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('/')
                .is_some_and(|m| m.len() == 8 && m.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}
/// The URI scheme of views.
pub const UI_SCHEME: &str = "ui://";
/// The tool the view is linked from.
pub const LINKED_TOOL: &str = "brief";

/// Does this client declare MCP Apps (the extension, with the view MIME type
/// in its `mimeTypes`)?
pub fn declares_apps(caps: Option<&ClientCapabilities>) -> bool {
    caps.and_then(|c| c.extensions.as_ref())
        .and_then(|e| e.get(EXTENSION_ID))
        .and_then(|s| s.get("mimeTypes"))
        .and_then(Value::as_array)
        .is_some_and(|m| m.iter().any(|t| t.as_str() == Some(MIME)))
}

/// `tool` with the link to the view in its `_meta` (kept beside any other
/// `_meta` it has).
pub fn link(tool: Tool) -> Tool {
    let mut m = tool.meta.clone().map(|m| m.0).unwrap_or_default();
    m.insert(
        "ui".into(),
        json!({"resourceUri": cockpit_uri(), "visibility": ["model"]}),
    );
    tool.with_meta(MetaObject(m))
}

/// A Portal origin the view may link to: `https://host[:port]` or
/// `http://` on a loopback host, with no path, query, fragment or
/// credentials, and only characters that need no escaping in an attribute.
pub fn valid_origin(s: &str) -> bool {
    let Some((scheme, host)) = s.split_once("://") else {
        return false;
    };
    let plain = !host.is_empty()
        && host.len() <= 200
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.:[]".contains(&b));
    // the host without its port: a bracketed host (`[::1]`) may be followed by
    // `:port`; any other host holds at most one `:`, and a port is 1 to 5
    // digits that fit a port, so `https://a:b`, `https://a:b:c` and `https://example.com:`
    // are not origins
    let port_ok = |p: &str| {
        (1..=5).contains(&p.len())
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u16>().is_ok()
    };
    let name = if host.starts_with('[') {
        match host.rfind(']') {
            Some(i) if host.len() == i + 1 => host,
            Some(i) if host[i + 1..].strip_prefix(':').is_some_and(port_ok) => &host[..=i],
            _ => return false,
        }
    } else {
        match host.split_once(':') {
            None => host,
            Some((h, p)) if port_ok(p) => h,
            Some(_) => return false,
        }
    };
    let loopback = matches!(name, "localhost" | "127.0.0.1" | "[::1]");
    // a real host: a name that starts with a letter, a digit or `[`, so
    // `https://:443`, `https://.` and `https://-` are not origins
    let real = match name.as_bytes() {
        [b'[', .., b']'] => name.len() > 2,
        [b, ..] => b.is_ascii_alphanumeric(),
        [] => false,
    };
    plain && real && (scheme == "https" || (scheme == "http" && loopback))
}

/// A raw Portal origin setting made safe: trimmed, with no trailing `/`, and
/// `None` unless [`valid_origin`].
pub(crate) fn origin_from(raw: Option<&str>) -> Option<String> {
    raw.map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| valid_origin(s))
}

const STYLE: &str = "\
:root{color-scheme:light dark;font:13px/1.4 system-ui,sans-serif}\
body{margin:0;padding:10px 12px}\
h1{font-size:13px;margin:0 0 8px;font-weight:600}\
dl{display:grid;grid-template-columns:max-content 1fr;gap:3px 12px;margin:0}\
dt{opacity:.7}dd{margin:0;overflow-wrap:anywhere;white-space:pre-line}\
.bad{font-weight:600}\
nav{margin-top:8px;display:flex;gap:12px;flex-wrap:wrap}\
a{color:inherit}\
#wait{opacity:.7}";

const SCRIPT: &str = r#"(function () {
  'use strict';
  var parent = window.parent;
  var root = document.getElementById('root');
  // the server writes at most one meta whose name ends in "-origin", and only
  // for a validated Portal origin (the name is not spelled out here so the page
  // text has no trace of it when no origin is configured)
  var origin = (document.querySelector('meta[name$="-origin"]') || {}).content || '';
  var LINKS = [['Portal home', '/'], ['Search', '/search'], ['More', '/more']];

  function clip(v, n) {
    var s = typeof v === 'string' ? v : typeof v === 'number' ? String(v) : '';
    return s.length > n ? s.slice(0, n - 1) + '…' : s;
  }
  function count(v) {
    return typeof v === 'number' && isFinite(v) ? String(v) : '?';
  }
  function row(dl, k, v, bad) {
    var dt = document.createElement('dt');
    dt.textContent = k;
    var dd = document.createElement('dd');
    dd.textContent = v;
    if (bad) dd.className = 'bad';
    dl.appendChild(dt);
    dl.appendChild(dd);
  }
  // the tickets in doing: how many, and the names of the last touched ones
  function working(sc) {
    var w = sc.working_on;
    if (!w || !w.total) return 'nothing';
    var names = (Array.isArray(w.items) ? w.items : []).slice(0, 3).map(function (r) {
      return clip(r && r.id, 12) + ' ' + clip(r && r.title, 60);
    });
    var more = w.total - names.length;
    if (more > 0) names.push('and ' + more + ' more');
    return [count(w.total)].concat(names).join('\n');
  }
  function age(s) {
    if (typeof s !== 'number' || !isFinite(s)) return '';
    if (s < 3600) return Math.floor(s / 60) + ' min ago';
    if (s < 172800) return Math.floor(s / 3600) + ' h ago';
    return Math.floor(s / 86400) + ' days ago';
  }
  // the newest status update, its age, and how many came since the last look
  function update(sc) {
    var u = sc.status_updates;
    var r = u && Array.isArray(u.recent) && u.recent[0];
    if (!r) return 'none';
    var facts = [age(u.newest_age_s)];
    if (u.new > 0) facts.push(u.new + ' new since the last look');
    return clip(r.title, 100) + '\n' + facts.filter(Boolean).join(', ');
  }
  function openLink(url) {
    parent.postMessage({ jsonrpc: '2.0', id: 'link-' + Date.now(), method: 'ui/open-link', params: { url: url } }, '*');
  }
  function size() {
    parent.postMessage({ jsonrpc: '2.0', method: 'ui/notifications/size-changed',
      params: { width: Math.ceil(document.documentElement.scrollWidth), height: Math.ceil(document.documentElement.scrollHeight) } }, '*');
  }
  function render(sc) {
    if (!sc || typeof sc !== 'object') return;
    var card = sc.card || {};
    var health = sc.health || {};
    var safe = card.safe !== undefined ? card.safe : health.safe;
    root.textContent = '';
    var h = document.createElement('h1');
    h.textContent = 'FlynnOS';
    root.appendChild(h);
    var dl = document.createElement('dl');
    row(dl, 'Safe', clip(safe, 8) || '?', safe !== 'yes');
    row(dl, 'Health', clip(health.card, 24) || '?');
    row(dl, 'Needs Flynn', count(sc.needs_flynn_total));
    row(dl, 'Working on', working(sc));
    row(dl, 'Last update', update(sc));
    root.appendChild(dl);
    if (origin) {
      var nav = document.createElement('nav');
      LINKS.forEach(function (l) {
        var a = document.createElement('a');
        a.textContent = l[0];
        a.href = origin + l[1];
        a.rel = 'noopener noreferrer';
        a.addEventListener('click', function (e) {
          e.preventDefault();
          openLink(origin + l[1]);
        });
        nav.appendChild(a);
      });
      root.appendChild(nav);
    }
    size();
  }
  window.addEventListener('message', function (e) {
    if (e.source !== parent) return;
    var m = e.data;
    if (!m || m.jsonrpc !== '2.0') return;
    if (m.id === 'init' && m.result) {
      parent.postMessage({ jsonrpc: '2.0', method: 'ui/notifications/initialized', params: {} }, '*');
    } else if (m.method === 'ui/notifications/tool-result' && m.params) {
      render(m.params.structuredContent);
    }
  });
  parent.postMessage({ jsonrpc: '2.0', id: 'init', method: 'ui/initialize',
    params: { protocolVersion: '2026-01-26', appInfo: { name: 'flynnos-cockpit', version: '1' }, appCapabilities: {} } }, '*');
})();"#;

fn csp_hash(s: &str) -> String {
    format!(
        "'sha256-{}'",
        crate::blobs::base64_encode(&disc_sha256::sha256(s.as_bytes()))
    )
}

/// The Content-Security-Policy of the page itself: nothing loads from
/// outside, nothing connects, and only this page's own script and style run.
pub fn page_csp() -> String {
    format!(
        "default-src 'none'; script-src {}; style-src {}; img-src 'none'; connect-src 'none'; \
         frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
        csp_hash(SCRIPT),
        csp_hash(STYLE)
    )
}

/// `s` with `& " < > '` escaped, for an attribute value.
fn escape_attr(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            c => o.push(c),
        }
    }
    o
}

/// The view's HTML. `portal` is used only if it is a [`valid_origin`]: it is
/// the only place a link target can come from.
pub fn cockpit_html(portal: Option<&str>) -> String {
    let portal_meta = portal
        .filter(|p| valid_origin(p))
        .map(|p| {
            format!(
                "<meta name=\"portal-origin\" content=\"{}\">\n",
                escape_attr(p)
            )
        })
        .unwrap_or_default();
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         {portal_meta}<title>FlynnOS</title>\n<style>{STYLE}</style>\n</head>\n<body>\n\
         <div id=\"root\"><p id=\"wait\">Waiting for the brief.</p></div>\n\
         <script>{SCRIPT}</script>\n</body>\n</html>\n",
        csp = page_csp()
    )
}

/// The `_meta` of the resource: no extra origins of any kind.
fn resource_meta() -> MetaObject {
    let mut m = serde_json::Map::new();
    m.insert(
        "ui".into(),
        json!({
            "csp": {"connectDomains": [], "resourceDomains": [], "frameDomains": [], "baseUriDomains": []},
            "prefersBorder": true
        }),
    );
    MetaObject(m)
}

/// The entry `resources/list` shows to a client that declares the extension.
pub fn resource() -> Resource {
    Resource::new(cockpit_uri(), "cockpit")
        .with_title("FlynnOS cockpit")
        .with_description(
            "A compact read-only card of the brief: safe, health, what needs Flynn, the tickets being worked on, the newest status update, Portal links. Shows the result of brief; calls no tool.",
        )
        .with_mime_type(MIME)
        .with_meta(resource_meta())
}

/// `resources/read` of the view, under the address it was asked for.
pub fn read(uri: &str, portal: Option<&str>) -> ResourceContents {
    ResourceContents::text(cockpit_html(portal), uri)
        .with_mime_type(MIME)
        .with_meta(resource_meta())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_gives_a_clean_origin_or_none() {
        assert_eq!(origin_from(None), None);
        assert_eq!(
            origin_from(Some(" https://portal.example.test/ ")).as_deref(),
            Some("https://portal.example.test")
        );
        // a path, query, quote or login in the setting never reaches a link
        for hostile in [
            "https://h/x?t=1",
            "https://h\"onload=",
            "https://user@h",
            "https://h/#t",
            "http://portal.example.test",
            "",
        ] {
            assert_eq!(origin_from(Some(hostile)), None, "{hostile}");
        }
    }

    #[test]
    fn origins() {
        assert!(valid_origin("https://portal.example"));
        assert!(valid_origin("https://portal.example:8443"));
        assert!(valid_origin("http://localhost:5173"));
        assert!(valid_origin("http://127.0.0.1:8080"));
        assert!(valid_origin("http://[::1]:8080"));
        assert!(valid_origin("http://[::1]"));
        for bad in [
            "https://a:b",
            "https://a:b:c",
            "https://example.com:",
            "https://a:99999999",
            "https://a:70000",
            "http://[::1]:",
            "http://[::1]:x",
            "http://portal.example",
            "http://127.0.0.1.evil.example",
            "http://[::1]x.example",
            "http://localhost.evil.example:80",
            "https://portal.example/x",
            "https://u@portal.example",
            "https://portal.example\"><script>",
            "javascript:alert(1)",
            "https://",
            "https://:443",
            "https://.",
            "https://-x.example",
            "https://[",
            "http://:80",
            "portal.example",
            "https://a b",
        ] {
            assert!(!valid_origin(bad), "{bad}");
        }
    }

    fn between<'a>(h: &'a str, open: &str, close: &str) -> &'a str {
        let a = h.find(open).expect(open) + open.len();
        let b = a + h[a..].find(close).expect(close);
        &h[a..b]
    }

    #[test]
    fn the_csp_hashes_match_the_served_script_and_style() {
        let h = cockpit_html(None);
        let csp = between(&h, "Content-Security-Policy\" content=\"", "\">");
        for (body, dir) in [
            (between(&h, "<script>", "</script>"), "script-src"),
            (between(&h, "<style>", "</style>"), "style-src"),
        ] {
            let want = format!("{dir} {}", csp_hash(body));
            assert!(csp.contains(&want), "{dir} hash does not match the page");
        }
        assert_eq!(h.matches("<script>").count(), 1);
        assert_eq!(h.matches("<style>").count(), 1);
    }

    #[test]
    fn the_meta_tag_escapes_what_an_attribute_needs_escaped() {
        assert_eq!(
            escape_attr("a&b\"c<d>e'f"),
            "a&amp;b&quot;c&lt;d&gt;e&#39;f"
        );
        assert_eq!(
            escape_attr("https://p.example:8443"),
            "https://p.example:8443"
        );
        // a valid origin passes through unchanged, so links still work
        assert!(
            cockpit_html(Some("https://p.example:8443"))
                .contains("content=\"https://p.example:8443\"")
        );
    }

    #[test]
    fn an_invalid_origin_never_reaches_the_page() {
        let h = cockpit_html(Some("https://x.example/\"><script>"));
        assert!(!h.contains("portal-origin"));
        assert!(cockpit_html(Some("https://p.example")).contains("content=\"https://p.example\""));
    }
}
