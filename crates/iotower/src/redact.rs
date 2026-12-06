//! Secrets never enter the feed. Fields whose name looks like a secret are
//! masked on arrival, and every message and field value is scrubbed, line by
//! line, in four passes:
//!
//! 1. **Authorization lines:** after an `authorization` key (`:` or `=`)
//!    the rest of the line is masked (`Authorization: Bearer x`,
//!    `authorization=Token x`, `{"Authorization":"Basic x", ...}`).
//! 2. **Key/value pairs anywhere:** a secret-looking key followed by `=` or
//!    `:` (spaces allowed around it, the key optionally quoted) has its value
//!    masked. Values end at whitespace or `& ; , } ] ) < >` and quotes, so
//!    pairs inside URLs, query strings, form bodies, JSON and escaped JSON
//!    are found; a quoted value is masked whole, spaces and all.
//! 3. **Words:** the word after `Bearer` / `Basic`, the word after a secret
//!    flag (`--password VALUE`), `-pVALUE`, passwords in URLs
//!    (`https://user:pw@host`), and well-known token formats (`ghp_`,
//!    `github_pat_`, `glpat-`, `xox?-`, `sk-`, `sk_live_`, `AKIA`/`ASIA` key
//!    ids, and JWTs `eyJ...`).
//! 4. **Home directories:** `/home/<name>` and `/Users/<name>` become `~`, so
//!    account names do not reach the feed.
//!
//! Limits: keys are matched as ASCII. A key spelled with Unicode look-alikes
//! (fullwidth letters, Cyrillic `а`) is not recognised, and a secret with no
//! key, no scheme word and no known format cannot be told from text. This is a
//! backstop, not a licence: sources must not log secrets at all.

use std::borrow::Cow;

/// What a masked value shows; the same mask the items layer uses.
pub const MASK: &str = "\u{2022}\u{2022}\u{2022}";

const SECRET_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "authorization",
    "cookie",
    "apikey",
    "api_key",
    "api-key",
    "access_key",
    "accesskey",
    "private_key",
    "privatekey",
    "credential",
    "session_key",
    "session_id",
    "sessionid",
    "signature",
    "jwt",
    "bearer",
];

/// Does a field or key of this name hold a secret?
pub fn is_secret_key(k: &str) -> bool {
    let k = k
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_ascii_lowercase();
    if k.is_empty() {
        return false;
    }
    matches!(k.as_str(), "auth" | "pwd" | "pass" | "pw" | "sid")
        || SECRET_WORDS.iter().any(|w| k.contains(w))
}

fn is_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

fn is_value_end(b: u8) -> bool {
    b.is_ascii_whitespace() || b"&;,}])<>\"'".contains(&b)
}

/// Pass 1: mask everything after an `authorization` key on this line.
fn auth_line(line: &str) -> Cow<'_, str> {
    let lower = line.to_ascii_lowercase();
    let mut from = 0;
    while let Some(p) = lower[from..].find("authorization") {
        let mut i = from + p + "authorization".len();
        let b = line.as_bytes();
        while i < b.len() && (b[i] == b'"' || b[i] == b'\'' || b[i] == b'\\' || b[i] == b' ') {
            i += 1;
        }
        if i < b.len() && (b[i] == b':' || b[i] == b'=') {
            let mut v = i + 1;
            while v < b.len() && b[v] == b' ' {
                v += 1;
            }
            let rest = &line[v..];
            if rest.is_empty() || rest == MASK {
                return Cow::Borrowed(line);
            }
            return Cow::Owned(format!("{}{MASK}", &line[..v]));
        }
        from = from + p + 1;
    }
    Cow::Borrowed(line)
}

/// Pass 2: secret key/value pairs.
fn pairs(line: &str) -> Cow<'_, str> {
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut changed = false;
    let mut i = 0;
    while i < b.len() {
        if !(is_key_byte(b[i]) && (i == 0 || !is_key_byte(b[i - 1]))) {
            let ch = line[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let ks = i;
        while i < b.len() && is_key_byte(b[i]) {
            i += 1;
        }
        let key = &line[ks..i];
        let mut j = i;
        // a closing quote of the key, plain or escaped
        if j + 1 < b.len() && b[j] == b'\\' && (b[j + 1] == b'"' || b[j + 1] == b'\'') {
            j += 2;
        } else if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
            j += 1;
        }
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        let is_sep =
            j < b.len() && (b[j] == b'=' || (b[j] == b':' && !line[j..].starts_with("://")));
        if !(is_sep && is_secret_key(key)) {
            out.push_str(key);
            continue;
        }
        let mut v = j + 1;
        while v < b.len() && (b[v] == b' ' || b[v] == b'\t') {
            v += 1;
        }
        out.push_str(&line[ks..v]);
        // a quoted value: plain or escaped quotes, masked whole
        let quote: Option<&str> = if line[v..].starts_with("\\\"") {
            Some("\\\"")
        } else if line[v..].starts_with("\\'") {
            Some("\\'")
        } else if v < b.len() && b[v] == b'"' {
            Some("\"")
        } else if v < b.len() && b[v] == b'\'' {
            Some("'")
        } else {
            None
        };
        if let Some(q) = quote {
            let start = v + q.len();
            let mut end = start;
            let close = loop {
                match line[end..].find(q) {
                    None => break None,
                    Some(p) => {
                        let at = end + p;
                        // a single-char quote preceded by a backslash is escaped
                        if q.len() == 1 && at > start && b[at - 1] == b'\\' {
                            end = at + 1;
                            continue;
                        }
                        break Some(at);
                    }
                }
            };
            let stop = close.unwrap_or(b.len());
            let inner = &line[start..stop];
            out.push_str(q);
            if inner.is_empty() || inner == MASK {
                out.push_str(inner);
            } else {
                out.push_str(MASK);
                changed = true;
            }
            if close.is_some() {
                out.push_str(q);
                i = stop + q.len();
            } else {
                i = stop;
            }
            continue;
        }
        let mut end = v;
        while end < b.len() && !is_value_end(b[end]) {
            end += 1;
        }
        let val = &line[v..end];
        if val.is_empty() || val == MASK {
            out.push_str(val);
        } else {
            out.push_str(MASK);
            changed = true;
        }
        i = end;
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(line)
    }
}

/// Is this run of token characters a well-known credential format?
fn known_token(t: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxs-",
        "xoxr-",
        "sk-",
        "sk_live_",
        "sk_test_",
        "rk_live_",
        "rk_test_",
        "pk_live_",
    ];
    if t.len() >= 20 && PREFIXES.iter().any(|p| t.starts_with(p)) {
        return true;
    }
    // AWS access key ids
    if t.len() == 20
        && (t.starts_with("AKIA") || t.starts_with("ASIA"))
        && t.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return true;
    }
    // JWTs: three base64url parts, the first a JSON header
    t.starts_with("eyJ") && t.len() >= 20 && t.split('.').filter(|p| !p.is_empty()).count() >= 3
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

/// Known token formats inside a word.
fn tokens_in(w: &str) -> Cow<'_, str> {
    let b = w.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        if !is_token_byte(b[i]) {
            i += 1;
            continue;
        }
        let s = i;
        while i < b.len() && is_token_byte(b[i]) {
            i += 1;
        }
        if known_token(&w[s..i]) {
            out.push_str(&w[last..s]);
            out.push_str(MASK);
            last = i;
        }
    }
    if last == 0 {
        Cow::Borrowed(w)
    } else {
        out.push_str(&w[last..]);
        Cow::Owned(out)
    }
}

/// `user:pw@` in a URL.
fn url_userinfo(w: &str) -> Option<String> {
    let i = w.find("://")?;
    let rest = &w[i + 3..];
    let host_end = rest.find('/').unwrap_or(rest.len());
    let at = rest[..host_end].rfind('@')?;
    let (user, pw) = rest[..at].split_once(':')?;
    if pw.is_empty() || pw == MASK {
        return None;
    }
    Some(format!("{}{user}:{MASK}{}", &w[..i + 3], &rest[at..]))
}

/// `-p` flags that are not passwords.
const P_FLAGS: &[&str] = &[
    "print", "printf", "print0", "perm", "path", "prune", "pthread", "pedantic", "pipe", "pie",
    "pg",
];

fn trimmed_lower(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .to_ascii_lowercase()
}

/// Pass 3: word rules.
fn words(line: &str) -> Cow<'_, str> {
    let mut out = String::with_capacity(line.len());
    let mut changed = false;
    let mut prev: Option<String> = None;
    let mut rest = line;
    while !rest.is_empty() {
        let ws = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..ws]);
        rest = &rest[ws..];
        if rest.is_empty() {
            break;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let w = &rest[..end];
        rest = &rest[end..];
        let bare = w.trim_matches(|c: char| c == '"' || c == '\'' || c == ',');
        let after_scheme = prev
            .as_deref()
            .is_some_and(|p| p == "bearer" || p == "basic");
        let after_flag = prev
            .as_deref()
            .is_some_and(|p| p.starts_with("--") && !p.contains('=') && is_secret_key(p))
            && !w.starts_with('-');
        let lower = trimmed_lower(w);
        prev = Some(lower.clone());
        if (after_scheme || after_flag) && !bare.is_empty() && bare != MASK {
            out.push_str(MASK);
            changed = true;
            continue;
        }
        if let Some(p) = w.strip_prefix("-p")
            && !p.is_empty()
            && !p.starts_with('-')
            && !p.starts_with('=')
            && p != MASK
            && !P_FLAGS.contains(&&w[1..])
        {
            out.push_str("-p");
            out.push_str(MASK);
            changed = true;
            continue;
        }
        if let Some(u) = url_userinfo(w) {
            out.push_str(&tokens_in(&u));
            changed = true;
            continue;
        }
        let t = tokens_in(w);
        if matches!(t, Cow::Owned(_)) {
            changed = true;
        }
        out.push_str(&t);
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(line)
    }
}

/// Pass 4: `/home/<name>` and `/Users/<name>` become `~`.
fn home_paths(line: &str) -> Cow<'_, str> {
    if !line.contains("/home/") && !line.contains("/Users/") {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut changed = false;
    while i < line.len() {
        let r = &line[i..];
        let pre = ["/home/", "/Users/"].into_iter().find(|p| r.starts_with(p));
        if let Some(p) = pre {
            let seg_end = r[p.len()..]
                .find(|c: char| c == '/' || c.is_whitespace() || c == '"' || c == '\'')
                .unwrap_or(r.len() - p.len());
            if seg_end > 0 {
                out.push('~');
                i += p.len() + seg_end;
                changed = true;
                continue;
            }
        }
        let ch = r.chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(line)
    }
}

fn line_redact(line: &str) -> Cow<'_, str> {
    let a = auth_line(line);
    let b = match pairs(&a) {
        Cow::Borrowed(_) => a,
        Cow::Owned(s) => Cow::Owned(s),
    };
    let c = match words(&b) {
        Cow::Borrowed(_) => b,
        Cow::Owned(s) => Cow::Owned(s),
    };
    match home_paths(&c) {
        Cow::Borrowed(_) => c,
        Cow::Owned(s) => Cow::Owned(s),
    }
}

/// The text with credentials masked, line by line. Idempotent.
pub fn redact_message(s: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let mut changed = false;
    for (n, line) in s.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let r = line_redact(line);
        if matches!(r, Cow::Owned(_)) {
            changed = true;
        }
        out.push_str(&r);
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_keys() {
        for k in [
            "token",
            "api_token",
            "X-Api-Key",
            "password",
            "Authorization",
            "\"secret\"",
            "auth",
            "--password",
            "client_secret",
            "AWS_SECRET_ACCESS_KEY",
            "pwd",
        ] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in ["author", "port", "vid", "unit", "", "message", "path"] {
            assert!(!is_secret_key(k), "{k}");
        }
    }

    /// Every leaking sample: none of the SECRET parts may survive, and the
    /// result is stable when redacted again.
    #[test]
    fn leaking_samples_are_masked() {
        let samples = [
            // headers and auth lines (review item 3)
            "Authorization: Bearer SECRET1.abc",
            "Authorization:Bearer SECRET1",
            "authorization=SECRET1",
            "Authorization: Token SECRET1",
            "Authorization: Basic SECRET1 extra SECRET2",
            "proxy-authorization: Negotiate SECRET1",
            r#"{"Authorization":"Bearer SECRET1","user":"bob"}"#,
            "bearer SECRET1",
            "basic SECRET1",
            // URLs, query strings, form bodies (review item 1)
            "GET /cb?code=1&token=SECRET1&state=2",
            "GET /cb?code=1;token=SECRET1;state=2",
            "fetch https://example.test/x?a=1&api_key=SECRET1 failed",
            "user=bob&password=SECRET1&remember=1",
            "params a=1,password=SECRET1,b=2",
            "connect https://u:SECRET1@example.test/x failed",
            "postgres://app:SECRET1@db.example.test:5432/app",
            // JSON (review item 2)
            r#"{"password":"SECRET1"}"#,
            r#"{"password" : "SECRET1 with spaces"}"#,
            r#"{ "token":"SECRET1", "ok": true }"#,
            r#"{"client_secret": "SECRET1", "x": 1}"#,
            r#"body={\"password\":\"SECRET1\"}"#,
            r#"{'password': 'SECRET1'}"#,
            r#"{"password":"SEC\"RET1"}"#,
            "password = SECRET1",
            "password: SECRET1",
            "Token: SECRET1",
            "token=SECRET1",
            "PASSWORD=SECRET1",
            // flags (review item 8)
            "mysql -u app --password SECRET1 db",
            "mysql -u app --password=SECRET1 db",
            "mysql -u app -pSECRET1 db",
            "curl --token SECRET1",
            // several on one line, and on later lines
            "a token=SECRET1 b password=SECRET2",
            "first line\nAuthorization: Bearer SECRET1\nlast",
        ];
        // known token formats, built at run time so no token-shaped literal
        // sits in the source (push protection would refuse it)
        let j = |a: &str, b: &str| format!("{a}{b}");
        let built = [
            j("pushed with ghp", "_SECRET1abcdefghijklmnopqrstuvwxyz"),
            j("github", "_pat_SECRET1_abcdefghijklmnopqrstuvwxyz"),
            j("key sk", "-SECRET1abcdefghijklmnopqrstu"),
            j("key sk", "_live_SECRET1abcdefghijklmn"),
            j("slack xox", "b-SECRET1-abcdefghijklmnop"),
            j("gitlab glp", "at-SECRET1abcdefghijklm"),
            j("aws AK", "IASECRET1ABCDEFGHI used"),
            j(
                "jwt ey",
                "JhbGciOiJIUzI1NiJ9.eyJzdWIiOiJTRUNSRVQxIn0.SECRET1sig",
            ),
        ];
        let all = samples
            .iter()
            .map(|s| (*s).to_owned())
            .chain(built)
            .collect::<Vec<String>>();
        for s in &all {
            let s = s.as_str();
            let r = redact_message(s);
            assert!(
                !r.contains("SECRET1") && !r.contains("SECRET2") && !r.contains("SEC\\\"RET1"),
                "leaked: {s:?} -> {r:?}"
            );
            assert!(r.contains(MASK), "{s:?} -> {r:?}");
            assert_eq!(redact_message(&r), r, "not stable: {s:?}");
        }
    }

    #[test]
    fn shapes_are_kept() {
        let cases = [
            ("token=abc123 ok", format!("token={MASK} ok")),
            ("a=1&token=abc&b=2", format!("a=1&token={MASK}&b=2")),
            (
                r#"{"password" : "x y"}"#,
                format!(r#"{{"password" : "{MASK}"}}"#),
            ),
            (
                "Authorization: Bearer abc.def",
                format!("Authorization: {MASK}"),
            ),
            (
                "https://u:pw@example.test/x",
                format!("https://u:{MASK}@example.test/x"),
            ),
            ("mysql -pabc", format!("mysql -p{MASK}")),
            (
                "data in /home/someone/.local/share",
                "data in ~/.local/share".to_string(),
            ),
            ("/Users/someone", "~".to_string()),
        ];
        for (input, want) in cases {
            assert_eq!(redact_message(input), want, "{input}");
        }
    }

    #[test]
    fn ordinary_lines_are_untouched_and_not_copied() {
        for s in [
            "usb device added port=1-1.2 vid=2341",
            "see https://example.test/a:b",
            "time 12:30:00",
            "  spaced\tline \n",
            "",
            "find . -print -perm 644",
            "the token expired",
            "error: password incorrect",
            "sk-learn is a library",
            "/home/",
        ] {
            assert!(matches!(redact_message(s), Cow::Borrowed(_)), "{s}");
        }
    }
}
