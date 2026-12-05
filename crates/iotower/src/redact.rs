//! Secrets never enter the feed: fields whose name looks like a secret are
//! masked on arrival, and the message is scrubbed of `Bearer <x>`,
//! `token=<x>` / `"password":"<x>"` pairs and passwords in URLs.
//!
//! This is a backstop, not a licence: sources must not log secrets at all.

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
    "private_key",
    "privatekey",
    "credential",
    "session_key",
    "signature",
];

/// Does a field or key of this name hold a secret?
pub fn is_secret_key(k: &str) -> bool {
    let k = k
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_ascii_lowercase();
    if k.is_empty() {
        return false;
    }
    k == "auth" || k == "pwd" || k == "pass" || SECRET_WORDS.iter().any(|w| k.contains(w))
}

/// The scheme words after which the next word is a credential.
fn is_scheme(w: &str) -> bool {
    let w = w
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_ascii_lowercase();
    w == "bearer" || w == "basic"
}

/// One word with its secret parts masked, and whether it is a secret key
/// with no value (so the next word is the value).
fn word(w: &str) -> (Cow<'_, str>, bool) {
    // user:pass@ in a URL
    if let Some(i) = w.find("://") {
        let rest = &w[i + 3..];
        let host_end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..host_end].rfind('@')
            && rest[..at].contains(':')
        {
            let user = &rest[..at].split(':').next().unwrap_or("");
            return (
                Cow::Owned(format!("{}{user}:{MASK}{}", &w[..i + 3], &rest[at..])),
                false,
            );
        }
        return (Cow::Borrowed(w), false);
    }
    let sep = w.find('=').or_else(|| w.find(':'));
    if let Some(i) = sep {
        let (k, v) = (&w[..i], &w[i + 1..]);
        if is_secret_key(k) {
            let v_clean = v.trim_matches(|c: char| c == '"' || c == '\'' || c == ',');
            if v_clean.is_empty() {
                return (Cow::Borrowed(w), true);
            }
            if v_clean == MASK {
                return (Cow::Borrowed(w), false);
            }
            return (Cow::Owned(format!("{k}{}{MASK}", &w[i..=i])), false);
        }
        return (Cow::Borrowed(w), false);
    }
    (Cow::Borrowed(w), false)
}

/// The message with credentials masked. Idempotent.
pub fn redact_message(s: &str) -> Cow<'_, str> {
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut mask_next = false;
    let mut rest = s;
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
        if mask_next && is_scheme(w) {
            // "Authorization: Bearer <x>": the scheme stays, <x> is masked
            out.push_str(w);
            continue;
        }
        if mask_next {
            mask_next = false;
            let trimmed = w.trim_matches(|c: char| c == '"' || c == '\'' || c == ',');
            if !trimmed.is_empty() && trimmed != MASK {
                out.push_str(MASK);
                changed = true;
                continue;
            }
        }
        let (m, key_only) = word(w);
        if matches!(m, Cow::Owned(_)) {
            changed = true;
        }
        out.push_str(&m);
        mask_next = key_only || is_scheme(w);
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
        ] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in ["author", "port", "vid", "unit", "", "message"] {
            assert!(!is_secret_key(k), "{k}");
        }
    }

    #[test]
    fn messages_are_scrubbed() {
        let cases = [
            (
                "Authorization: Bearer abc.def",
                format!("Authorization: Bearer {MASK}"),
            ),
            ("token=abc123 ok", format!("token={MASK} ok")),
            (
                "{\"password\":\"hunter2\"}",
                format!("{{\"password\":{MASK}"),
            ),
            ("password: hunter2", format!("password: {MASK}")),
            (
                "fetch https://u:pw@example.test/x failed",
                format!("fetch https://u:{MASK}@example.test/x failed"),
            ),
            ("basic dXNlcjpwYXNz", format!("basic {MASK}")),
        ];
        for (input, want) in cases {
            assert_eq!(redact_message(input), want, "{input}");
            // idempotent
            assert_eq!(redact_message(&want), want, "{want}");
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
        ] {
            assert!(matches!(redact_message(s), Cow::Borrowed(_)), "{s}");
        }
    }
}
