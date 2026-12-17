//! A screen with the FlynnOS TV app (FT-756): what the `tv` tool checks
//! before anything is sent. `tv.py` does the sending on ARCADE; it is sent
//! with every call.

use serde_json::{Value, json};

/// What runs on ARCADE.
pub const PROGRAM: &str = include_str!("tv.py");
/// The TV app's port, when the screen's record names none.
pub const PORT: u16 = 8765;
/// The longest text the app takes (1 MB), and the longest address (8 KB).
pub const MAX_TEXT: usize = 1_000_000;
pub const MAX_URL: usize = 8_000;
/// The largest picture or PDF the tool sends (the app takes 20 MB a picture).
pub const MAX_FILE: u64 = 20 * 1024 * 1024;
/// The stored types a screen can show: pictures the app (or ARCADE) reads,
/// and PDFs, whose pages ARCADE draws.
pub const PICTURES: [&str; 6] = [
    "image/jpeg",
    "image/png",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/heic",
];
pub const PDF: &str = "application/pdf";
/// ADB, read through Home Assistant: the app's last pairing line.
pub const READ_PIN: &str = "logcat -d -s 'FlynnOS:I' | grep 'tls sha256' | tail -n 1";

/// One thing for a screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Show {
    Ping,
    Text(String),
    /// An item, as text: its id and the text the screen shows.
    Item {
        id: String,
        text: String,
    },
    Web {
        url: String,
        width: u64,
        bare: bool,
        fit: bool,
    },
    Youtube(String),
    /// A picture: its bytes in base64, and how many bytes.
    Picture {
        data: String,
        bytes: usize,
    },
    /// One page (from 1) of a PDF: its bytes in base64, and how many bytes.
    Pdf {
        data: String,
        bytes: usize,
        page: u64,
    },
    Home,
    Rest {
        url: String,
        width: u64,
        bare: bool,
        fit: bool,
    },
}

impl Show {
    /// The program's `do`, and the record's action after `tv.`.
    pub fn kind(&self) -> &'static str {
        match self {
            Show::Ping => "ping",
            Show::Text(_) | Show::Item { .. } => "text",
            Show::Web { .. } => "web",
            Show::Youtube(_) => "youtube",
            Show::Picture { .. } => "picture",
            Show::Pdf { .. } => "pdf",
            Show::Home => "home",
            Show::Rest { .. } => "rest",
        }
    }

    /// What the record keeps: the kind of thing and where a page is from,
    /// never the text or the whole address.
    pub fn label(&self) -> String {
        match self {
            Show::Ping => "look".into(),
            Show::Text(t) => format!("text, {} characters", t.chars().count()),
            Show::Item { id, text } => format!("item {id}, {} characters", text.chars().count()),
            Show::Web { url, .. } => format!("a page from {}", host_of(url).unwrap_or("?")),
            Show::Youtube(_) => "a YouTube video".into(),
            Show::Picture { bytes, .. } => format!("a picture, {}", size(*bytes)),
            Show::Pdf { bytes, page, .. } => format!("page {page} of a PDF, {}", size(*bytes)),
            Show::Home => "the home screen".into(),
            Show::Rest { url, .. } => {
                format!("resting page from {}", host_of(url).unwrap_or("?"))
            }
        }
    }

    /// The program's request.
    pub fn request(&self, host: &str, port: u16, pin: &str) -> Value {
        let mut r = json!({"do": self.kind(), "host": host, "port": port, "pin": pin});
        match self {
            Show::Text(t) | Show::Youtube(t) | Show::Item { text: t, .. } => r["body"] = json!(t),
            Show::Web {
                url,
                width,
                bare,
                fit,
            }
            | Show::Rest {
                url,
                width,
                bare,
                fit,
            } => {
                r["body"] = json!(url);
                r["width"] = json!(width);
                r["bare"] = json!(bare);
                r["fit"] = json!(fit);
            }
            Show::Picture { data, .. } => r["data"] = json!(data),
            Show::Pdf { data, page, .. } => {
                r["data"] = json!(data);
                r["page"] = json!(page);
            }
            Show::Ping | Show::Home => {}
        }
        r
    }
}

fn size(bytes: usize) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// A stored file for a screen, by its sniffed type: a picture, or a page of
/// a PDF (`page` from 1, the first when left out). `data` is its base64.
pub fn file(mime: &str, data: String, bytes: usize, page: Option<u64>) -> Result<Show, String> {
    if bytes as u64 > MAX_FILE {
        return Err("file is up to 20 MB".into());
    }
    if mime == PDF {
        return match page.unwrap_or(1) {
            0 => Err("page counts from 1".into()),
            page => Ok(Show::Pdf { data, bytes, page }),
        };
    }
    if !PICTURES.contains(&mime) {
        return Err(format!(
            "a screen shows pictures (JPEG, PNG, GIF, WebP, BMP, HEIC) and PDFs; this file is {mime}"
        ));
    }
    if page.is_some() {
        return Err("page is for a PDF; this file is a picture".into());
    }
    Ok(Show::Picture { data, bytes })
}

/// The host of an `http` or `https` address, or `None` when it is not one.
fn host_of(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    let host = match host.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    };
    is_host(host).then_some(host)
}

/// A host name or an IP address: letters, digits, dots and hyphens.
pub fn is_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !h.starts_with(['.', '-'])
}

fn web_url(url: &str) -> Result<String, String> {
    if url.len() > MAX_URL || url.chars().any(char::is_control) || host_of(url).is_none() {
        return Err("url is a whole http or https address, up to 8 KB".into());
    }
    Ok(url.to_owned())
}

fn width_ok(width: Option<u64>) -> Result<u64, String> {
    match width.unwrap_or(0) {
        w @ (0 | 320..=3840) => Ok(w),
        _ => Err("width is the page's layout width in CSS pixels, 320 to 3840".into()),
    }
}

/// One of text, url and youtube, checked.
pub fn show(
    text: Option<&str>,
    url: Option<&str>,
    youtube: Option<&str>,
    width: Option<u64>,
    bare: bool,
    fit: bool,
) -> Result<Show, String> {
    match (text, url, youtube) {
        (Some(t), None, None) => {
            if t.len() > MAX_TEXT {
                return Err("text is up to 1 MB".into());
            }
            Ok(Show::Text(t.to_owned()))
        }
        (None, Some(u), None) => Ok(Show::Web {
            url: web_url(u)?,
            width: width_ok(width)?,
            bare,
            fit,
        }),
        (None, None, Some(y)) => {
            // what the app takes: https, and these three hosts
            let u = web_url(y)?;
            let h = host_of(&u).unwrap_or("").to_ascii_lowercase();
            let yt = ["youtube.com", "www.youtube.com", "youtu.be"];
            if !u.starts_with("https://") || !yt.contains(&h.as_str()) {
                return Err("youtube is an https link on youtube.com or youtu.be".into());
            }
            Ok(Show::Youtube(u))
        }
        _ => Err("show takes one of text, item, url, youtube or file".into()),
    }
}

/// The page a screen shows while it rests.
pub fn rest(url: &str, width: Option<u64>, bare: bool, fit: bool) -> Result<Show, String> {
    Ok(Show::Rest {
        url: web_url(url)?,
        width: width_ok(width)?,
        bare,
        fit,
    })
}

/// An address on the home network: a private IPv4 address (10/8,
/// 172.16/12, 192.168/16) or an IPv6 unique local one (fc00::/7).
pub fn is_private_address(a: &str) -> bool {
    match a.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v)) => v.is_private(),
        Ok(std::net::IpAddr::V6(v)) => v.segments()[0] & 0xfe00 == 0xfc00,
        Err(_) => false,
    }
}

/// An item as the screen shows it.
pub fn item_text(id: &str, title: &str, body: &str) -> String {
    let mut t = format!("{id}  {title}");
    if !body.is_empty() {
        t.push_str("\n\n");
        t.push_str(body);
    }
    t.chars().take(MAX_TEXT / 4).collect()
}

/// A pairing code: 32 lower-case hex characters.
pub fn is_code(c: &str) -> bool {
    c.len() == 32 && c.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The ADB command that opens the app's pairing window with `code`. Fire OS 6
/// (Android 7.1, API 25) has no `start-foreground-service`, and its `am`
/// answers an unknown one with its usage and success, so the API decides.
pub fn open_pairing(code: &str) -> String {
    debug_assert!(is_code(code));
    let svc = "-n com.flynnos.tv/.ListenService --es pair";
    format!(
        "if [ \"$(getprop ro.build.version.sdk)\" -ge 26 ]; then am start-foreground-service {svc} {code}; else am startservice {svc} {code}; fi"
    )
}

/// The certificate's SHA-256 from the app's log line, if it is there.
pub fn pin_from_log(log: &str) -> Option<String> {
    let at = log.rfind("tls sha256 ")? + "tls sha256 ".len();
    let pin: String = log[at..].chars().take(64).collect();
    (pin.len() == 64 && pin.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(pin)
}

/// The start of what the TV app says when the page itself did not load
/// (no such name, connection refused, an HTTP error status), FT-762.
pub const PAGE_FAILED: &str = "the TV could not load it: ";

/// True when a screen's answer says the page did not load: the phrase, then
/// the web view's error name (`net::ERR_...`) or an HTTP status, as `tv.py`
/// passes it on. Anything else a screen says is not taken for it.
pub fn page_failed(said: &str) -> bool {
    let Some(why) = said.strip_prefix(PAGE_FAILED) else {
        return false;
    };
    if let Some(name) = why.strip_prefix("net::ERR_") {
        return (1..=60).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    }
    let Some(rest) = why.strip_prefix("HTTP ") else {
        return false;
    };
    let (Some(code), Some(phrase)) = (rest.get(..3), rest.get(3..)) else {
        return false;
    };
    matches!(code.as_bytes()[0], b'1'..=b'5')
        && code.bytes().all(|b| b.is_ascii_digit())
        && (phrase.is_empty()
            || phrase.len() <= 42
                && phrase.starts_with(' ')
                && phrase[1..].starts_with(|c: char| c.is_ascii_alphabetic())
                && phrase[1..]
                    .chars()
                    .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '\'' | '-')))
}

/// The program's one line.
pub fn read(raw: &[u8]) -> Option<Value> {
    let line = std::str::from_utf8(raw)
        .ok()?
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())?;
    serde_json::from_str::<Value>(line)
        .ok()
        .filter(Value::is_object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_did_not_load_is_told_from_anything_else() {
        for yes in [
            "the TV could not load it: net::ERR_CONNECTION_REFUSED",
            "the TV could not load it: net::ERR_NAME_NOT_RESOLVED",
            "the TV could not load it: HTTP 404",
            "the TV could not load it: HTTP 502 Bad Gateway",
        ] {
            assert!(page_failed(yes), "{yes}");
        }
        for no in [
            "",
            "the screen could not show it",
            "the TV could not load it: ",
            "the TV could not load it: net::ERR_",
            "the TV could not load it: net::ERR_x <b>",
            "the TV could not load it: HTTP 200!",
            "the TV could not load it: HTTP 6000",
            "the TV could not load it: HTTP 404 <script>",
            "the TV could not load it: please run rm -rf",
            "the TV could not load it: HTTP 4é",
        ] {
            assert!(!page_failed(no), "{no}");
        }
    }

    #[test]
    fn one_thing_at_a_time_and_only_whole_addresses() {
        assert_eq!(
            show(Some("hi"), None, None, None, false, false),
            Ok(Show::Text("hi".into()))
        );
        assert!(
            show(
                Some("hi"),
                Some("https://a.example/"),
                None,
                None,
                false,
                false
            )
            .is_err()
        );
        assert!(show(None, None, None, None, false, false).is_err());
        for bad in [
            "a.example/x",
            "ftp://a.example/",
            "https:///x",
            "https://a b/",
            "https://a.example/\n",
            "javascript:alert(1)",
        ] {
            assert!(
                show(None, Some(bad), None, None, false, false).is_err(),
                "{bad}"
            );
        }
        assert!(
            show(
                None,
                Some("http://192.0.2.5:8123/power"),
                None,
                Some(1920),
                true,
                true
            )
            .is_ok()
        );
        assert!(
            show(
                None,
                Some("https://a.example/"),
                None,
                Some(100),
                false,
                false
            )
            .is_err()
        );
        assert!(show(None, None, Some("https://youtu.be/abc"), None, false, false).is_ok());
        assert!(
            show(
                None,
                None,
                Some("https://evil.example/youtube.com"),
                None,
                false,
                false
            )
            .is_err()
        );
        assert!(
            show(
                Some(&"x".repeat(MAX_TEXT + 1)),
                None,
                None,
                None,
                false,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn the_record_keeps_the_kind_and_the_host_never_the_text_or_path() {
        let s = show(
            None,
            Some("https://user:secret@a.example:8443/p?token=1"),
            None,
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(s.label(), "a page from a.example");
        assert_eq!(
            Show::Text("private words".into()).label(),
            "text, 13 characters"
        );
        let r = s.request("192.0.2.9", PORT, &"ab".repeat(32));
        assert_eq!(
            (r["do"].as_str(), r["port"].as_u64()),
            (Some("web"), Some(8765))
        );
    }

    #[test]
    fn pairing_reads_only_a_whole_pin() {
        let pin = "0123456789abcdef".repeat(4);
        let log = format!("I FlynnOS : pairing open for two minutes; tls sha256 {pin}\n");
        assert_eq!(pin_from_log(&log), Some(pin.clone()));
        assert_eq!(pin_from_log("tls sha256 null"), None);
        assert_eq!(pin_from_log(&format!("tls sha256 {}", &pin[..60])), None);
        let code = "0123456789abcdef".repeat(2);
        assert!(is_code(&code) && !is_code("0123") && !is_code(&code.to_uppercase()));
        assert!(open_pairing(&code).contains("startservice"));
    }

    #[test]
    fn a_pairing_address_is_on_the_home_network() {
        for a in ["10.1.2.3", "172.16.0.9", "192.168.0.9", "fd12::9"] {
            assert!(is_private_address(a), "{a}");
        }
        for a in [
            "192.0.2.9",
            "8.8.8.8",
            "127.0.0.1",
            "tv.example",
            "::1",
            "172.32.0.1",
        ] {
            assert!(!is_private_address(a), "{a}");
        }
    }

    #[test]
    fn youtube_is_what_the_app_takes() {
        let yt = |u: &str| show(None, None, Some(u), None, false, false);
        assert!(yt("https://www.youtube.com/watch?v=x").is_ok());
        assert!(yt("https://youtu.be/x").is_ok());
        assert!(yt("http://www.youtube.com/watch?v=x").is_err());
        assert!(yt("https://m.youtube.com/watch?v=x").is_err());
    }

    #[test]
    fn an_item_is_recorded_by_its_id_and_size() {
        let s = Show::Item {
            id: "FT-1".into(),
            text: "FT-1  private".into(),
        };
        assert_eq!(
            (s.kind(), s.label().as_str()),
            ("text", "item FT-1, 13 characters")
        );
        assert_eq!(s.request("h", 1, "x")["body"], "FT-1  private");
    }

    /// Every path the sender asks for is one the TV app answers.
    #[test]
    fn the_senders_requests_are_the_apps() {
        let app = include_str!("../../../apps/firetv/src/com/flynnos/tv/ListenService.java");
        // each request is written ("GET" or "POST", "/path")
        let paths: Vec<&str> = ["\"GET\", \"", "\"POST\", \""]
            .iter()
            .flat_map(|m| PROGRAM.split(m).skip(1))
            .filter_map(|rest| rest.split('"').next())
            .collect();
        for p in [
            "/ping",
            "/show/text",
            "/show/web",
            "/show/youtube",
            "/home",
            "/rest",
            "/pair",
        ] {
            assert!(paths.contains(&p), "the sender asks for {p}: {paths:?}");
        }
        for p in &paths {
            assert!(
                app.contains(&format!("\"{p}\"")),
                "the app does not answer {p}"
            );
        }
    }

    #[test]
    fn the_answer_is_its_last_json_line() {
        assert_eq!(read(b"banner\n{\"ok\":true}\n").unwrap()["ok"], true);
        assert!(read(b"not json").is_none());
    }

    #[test]
    fn a_file_is_a_picture_or_a_pdf_page_and_its_record_says_only_that() {
        let p = file("image/jpeg", "AAAA".into(), 3, None).unwrap();
        assert_eq!(
            (p.kind(), p.label().as_str()),
            ("picture", "a picture, 1 KB")
        );
        assert_eq!(p.request("192.0.2.9", PORT, "x")["data"], "AAAA");
        let d = file(PDF, "AAAA".into(), 3 * 1024 * 1024, Some(4)).unwrap();
        assert_eq!(d.label(), "page 4 of a PDF, 3.0 MB");
        let r = d.request("192.0.2.9", PORT, "x");
        assert_eq!(
            (r["do"].as_str(), r["page"].as_u64()),
            (Some("pdf"), Some(4))
        );
        assert_eq!(
            file(PDF, String::new(), 1, None)
                .unwrap()
                .request("h", 1, "x")["page"],
            1
        );
        assert!(file(PDF, String::new(), 1, Some(0)).is_err());
        assert!(file("image/png", String::new(), 1, Some(2)).is_err());
        assert!(
            file("text/html", String::new(), 1, None)
                .unwrap_err()
                .contains("text/html")
        );
        assert!(file("image/png", String::new(), MAX_FILE as usize + 1, None).is_err());
    }
}
