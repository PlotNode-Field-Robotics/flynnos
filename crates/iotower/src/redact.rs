//! Secrets never enter the feed. Fields whose name looks like a secret are
//! masked on arrival, and every message and field value is scrubbed, line by
//! line:
//!
//! 1. **Authorization lines:** after an `authorization` key (`:` or `=`)
//!    the rest of the line is masked, when what follows looks like a
//!    credential (a scheme word like `Bearer`, or an opaque token).
//! 2. **Key/value pairs anywhere:** a secret-looking key followed by `=` or
//!    `:` (spaces, tabs and Unicode spaces allowed around it, the key
//!    optionally quoted), or by a tab, or for unambiguous keys like `passwd`
//!    by a space, has its value masked. Values end at whitespace or
//!    `& ; , } ] ) < >` and quotes, so pairs inside URLs, query strings, form
//!    bodies, JSON and escaped JSON are found. A quoted value is masked whole;
//!    a value opening with `[ { ( <` is masked to its matching close. Counts
//!    (`max_tokens=4096`, `pass=2`) are not secrets and stay.
//! 3. **XML:** `<password>...</password>` content is masked.
//! 4. **Words:** a token-like word after `Bearer` / `Basic`, the word after a
//!    secret flag (`--password VALUE`), `-pVALUE` (not short flags like
//!    `-pr` or ports like `-p2222`), passwords in URLs
//!    (`https://user:pw@host`), and well-known token formats (`ghp_`,
//!    `github_pat_`, `glpat-`, `xox?-`, `sk-`, `sk_live_`, `AKIA`/`ASIA` key
//!    ids, and JWTs `eyJ...`).
//! 5. **Home directories:** `/home/<name>` and `/Users/<name>` become `~`
//!    (never inside URLs), so account names do not reach the feed.
//!
//! **Percent-encoding:** a line with `%XX` escapes is also checked in its
//! decoded form (`pass%77ord=x`, `password%3Dx`, an encoded `redirect_uri`).
//! If the decoded form holds a secret, the decoded line, masked, is what is
//! kept.
//!
//! **YAML block values:** after `secret: |` (or `>`), the following lines of
//! the block are masked.
//!
//! **The device scrubber's rules** (kora-core, one list for both, FT-1806):
//! a line of a private key block is hidden by it, also when the block's lines
//! arrive in separate messages of one source ([`Redactor`]); and after the
//! rules above, its password, secret flag and cookie rules take what they
//! leave (`password=a,b` whole, every cookie pair).
//!
//! Limits: keys are matched as ASCII. A key spelled with Unicode look-alikes
//! (fullwidth letters, Cyrillic `а`) is not recognised, and a secret with no
//! key, no scheme word and no known format cannot be told from text. This is a
//! backstop, not a licence: sources must not log secrets at all.

use kora_core::Scrubber;
use kora_core::scrub::{cut_password_values, mask_behind_names};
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

/// Secret keys that are also ordinary English words: only `=`, `:` or a tab
/// make them a pair, never a plain space ("the token expired").
const PLAIN_WORDS: &[&str] = &[
    "token",
    "tokens",
    "secret",
    "secrets",
    "password",
    "passwords",
    "passphrase",
    "authorization",
    "cookie",
    "cookies",
    "signature",
    "credential",
    "credentials",
    "auth",
    "pass",
    "bearer",
    "jwt",
];

/// Short password names, matched only as the last whole part of a key name
/// (`db_pass`, `wifiPsk`, not `bypass` or `compass`).
const SHORT_PASSWORDS: &[&str] = &[
    "pass",
    "pw",
    "psk",
    "passcode",
    "dbpass",
    "dbpw",
    "rootpass",
    "userpass",
    "adminpass",
    "smtppass",
    "wifipass",
    "wifipsk",
];

/// Is the last part of a key name (split at `_ - .` and camelCase) a short
/// password name?
fn short_password_name(k: &str) -> bool {
    let k = k.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let k = k.rsplit(['_', '-', '.']).next().unwrap_or("");
    let camel = k
        .as_bytes()
        .windows(2)
        .rposition(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
        .map_or(k, |i| &k[i + 1..]);
    [k, camel]
        .iter()
        .any(|p| SHORT_PASSWORDS.iter().any(|w| p.eq_ignore_ascii_case(w)))
}

/// A status word after a key that is just `pass` (`first pass: ok`), or a
/// test name in `--- PASS: TestName`.
fn pass_status(before: &str, key: &str, val: &str) -> bool {
    if !key.eq_ignore_ascii_case("pass") {
        return false;
    }
    (key == "PASS" && before.ends_with("--- "))
        || [
            "ok",
            "okay",
            "done",
            "true",
            "false",
            "yes",
            "no",
            "none",
            "null",
            "fail",
            "failed",
            "passed",
            "skipped",
            "success",
            "error",
            "running",
            "complete",
            "completed",
        ]
        .iter()
        .any(|w| val.trim_end_matches(['.', ':']).eq_ignore_ascii_case(w))
}

fn norm_key(k: &str) -> String {
    k.trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_ascii_lowercase()
}

/// Does a field or key of this name hold a secret?
pub fn is_secret_key(k: &str) -> bool {
    short_password_name(k) || long_secret_key(k)
}

/// A secret key by every rule but the short password names.
fn long_secret_key(k: &str) -> bool {
    let k = norm_key(k);
    if k.is_empty() {
        return false;
    }
    matches!(k.as_str(), "auth" | "pwd" | "pass" | "pw" | "sid")
        || SECRET_WORDS.iter().any(|w| k.contains(w))
}

/// A key whose all-digit value is a count, not a secret.
fn counts_numbers(k: &str) -> bool {
    let k = norm_key(k);
    k == "pass" || k == "sid" || k.contains("tokens") || k.ends_with("_count")
}

fn is_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

fn is_value_end(b: u8) -> bool {
    b.is_ascii_whitespace() || b"&;,}])<>\"'".contains(&b)
}

fn is_space(c: char) -> bool {
    c == ' '
        || c == '\t'
        || c == '\u{a0}'
        || c == '\u{3000}'
        || c == '\u{202f}'
        || c == '\u{205f}'
        || ('\u{2000}'..='\u{200a}').contains(&c)
}

/// The first index at or after `i` that is not a space (any kind).
fn skip_ws(line: &str, mut i: usize) -> usize {
    while let Some(c) = line[i..].chars().next() {
        if !is_space(c) {
            break;
        }
        i += c.len_utf8();
    }
    i
}

fn url_safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~+/=".contains(c)
}

/// A word that looks like an opaque token: 8 or more base64/url-safe chars.
fn token_like(w: &str) -> bool {
    let w = w.trim_matches(|c: char| c == '"' || c == '\'' || c == ',');
    w.len() >= 8 && w.chars().all(url_safe)
}

/// Authorization scheme words.
fn is_scheme_word(w: &str) -> bool {
    matches!(
        norm_key(w).as_str(),
        "bearer"
            | "basic"
            | "token"
            | "digest"
            | "negotiate"
            | "ntlm"
            | "hoba"
            | "mutual"
            | "apikey"
            | "aws4-hmac-sha256"
            | "sso"
    )
}

/// After an authorization key: does this look like a credential (a scheme
/// word, or an opaque token)?
fn looks_like_cred(rest: &str) -> bool {
    let first = rest
        .trim_start_matches(|c: char| c == '"' || c == '\'' || is_space(c))
        .split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',')
        .next()
        .unwrap_or("");
    if is_scheme_word(first) {
        return true;
    }
    // an opaque word: 8+ url-safe chars, not a plain word ("Rejected")
    first.len() >= 8
        && first.chars().all(url_safe)
        && !first.chars().all(|c| c.is_ascii_alphabetic())
}

/// Pass 1: mask everything after an `authorization` key on this line, when
/// it looks like a credential.
fn auth_line(line: &str) -> Cow<'_, str> {
    let lower = line.to_ascii_lowercase();
    let b = line.as_bytes();
    let mut from = 0;
    while let Some(p) = lower[from..].find("authorization") {
        let mut i = from + p + "authorization".len();
        while i < b.len() && (b[i] == b'"' || b[i] == b'\'' || b[i] == b'\\') {
            i += 1;
        }
        i = skip_ws(line, i);
        if i < b.len() && (b[i] == b':' || b[i] == b'=') {
            let v = skip_ws(line, i + 1);
            let rest = &line[v..];
            if rest.is_empty() || rest == MASK || !looks_like_cred(rest) {
                return Cow::Borrowed(line);
            }
            return Cow::Owned(format!("{}{MASK}", &line[..v]));
        }
        from = from + p + 1;
    }
    Cow::Borrowed(line)
}

/// The index just past the bracket matching the one at `open` (quotes are
/// skipped), and whether it was found.
fn matching_close(line: &str, open: usize) -> (usize, bool) {
    let b = line.as_bytes();
    let (o, c) = match b[open] {
        b'[' => (b'[', b']'),
        b'{' => (b'{', b'}'),
        b'(' => (b'(', b')'),
        _ => (b'<', b'>'),
    };
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = open;
    while i < b.len() {
        let x = b[i];
        if let Some(q) = quote {
            if x == b'\\' {
                i += 2;
                continue;
            }
            if x == q {
                quote = None;
            }
        } else if x == b'"' || x == b'\'' {
            quote = Some(x);
        } else if x == o {
            depth += 1;
        } else if x == c {
            depth -= 1;
            if depth == 0 {
                return (i + 1, true);
            }
        }
        i += 1;
    }
    (b.len(), false)
}

/// YAML block indicators (`|`, `>-`, ...): not a value of their own.
fn is_block_indicator(v: &str) -> bool {
    matches!(v, "|" | ">" | "|-" | "|+" | ">-" | ">+")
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
        // authorization values are judged as a whole line (pass 1)
        if !is_secret_key(key) || norm_key(key).contains("authorization") {
            out.push_str(key);
            continue;
        }
        let mut j = i;
        // a closing quote of the key, plain or escaped
        if j + 1 < b.len() && b[j] == b'\\' && (b[j + 1] == b'"' || b[j + 1] == b'\'') {
            j += 2;
        } else if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
            j += 1;
        }
        let k2 = skip_ws(line, j);
        let sep =
            k2 < b.len() && (b[k2] == b'=' || (b[k2] == b':' && !line[k2..].starts_with("://")));
        let v = if sep {
            skip_ws(line, k2 + 1)
        } else if j == i && k2 > j && k2 < b.len() {
            // no separator: a tab, or a space after an unambiguous key
            let gap = &line[j..k2];
            // a short name alone does not make `db_pass value` a pair
            let plain = PLAIN_WORDS.contains(&norm_key(key).as_str()) || !long_secret_key(key);
            if gap.contains('\t') || !plain {
                k2
            } else {
                out.push_str(key);
                continue;
            }
        } else {
            out.push_str(key);
            continue;
        };
        out.push_str(&line[ks..v]);
        if v >= b.len() {
            i = v;
            continue;
        }
        // a bracketed value: masked to its matching close
        if b"[{(<".contains(&b[v]) {
            let (end, closed) = matching_close(line, v);
            let inner_end = if closed { end - 1 } else { end };
            let inner = &line[v + 1..inner_end];
            out.push_str(&line[v..=v]);
            if inner.is_empty() || inner == MASK {
                out.push_str(inner);
            } else {
                out.push_str(MASK);
                changed = true;
            }
            if closed {
                out.push_str(&line[end - 1..end]);
            }
            i = end;
            continue;
        }
        // a quoted value: plain or escaped quotes, masked whole
        let quote: Option<&str> = if line[v..].starts_with("\\\"") {
            Some("\\\"")
        } else if line[v..].starts_with("\\'") {
            Some("\\'")
        } else if b[v] == b'"' {
            Some("\"")
        } else if b[v] == b'\'' {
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
            // `token='' X`: an empty quoted value, then the real one
            if inner.is_empty() && close.is_some() {
                let w = skip_ws(line, i);
                if w > i && w < b.len() {
                    let mut e = w;
                    while e < b.len() && !b[e].is_ascii_whitespace() {
                        e += 1;
                    }
                    if &line[w..e] != MASK {
                        out.push_str(&line[i..w]);
                        out.push_str(MASK);
                        changed = true;
                        i = e;
                    }
                }
            }
            continue;
        }
        let mut end = v;
        while end < b.len() && !is_value_end(b[end]) {
            end += 1;
        }
        let val = &line[v..end];
        let count =
            !val.is_empty() && val.bytes().all(|c| c.is_ascii_digit()) && counts_numbers(key);
        // `db_pass: Bearer x`: the word rules take what follows the scheme
        let status = pass_status(&line[..ks], key, val)
            || (short_password_name(key) && matches!(norm_key(val).as_str(), "bearer" | "basic"));
        if val.is_empty() || val == MASK || is_block_indicator(val) || count || status {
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

/// Pass 3: `<password>...</password>`.
fn xml(line: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let mut last = 0;
    let mut from = 0;
    while let Some(p) = line[from..].find('<') {
        let at = from + p;
        from = at + 1;
        let Some(gt) = line[at..].find('>') else {
            break;
        };
        let name = &line[at + 1..at + gt];
        if name.is_empty() || !name.bytes().all(is_key_byte) || !is_secret_key(name) {
            continue;
        }
        let start = at + gt + 1;
        let end = line[start..].find('<').map_or(line.len(), |q| start + q);
        let inner = &line[start..end];
        if inner.trim().is_empty() || inner == MASK {
            continue;
        }
        out.push_str(&line[last..start]);
        out.push_str(MASK);
        last = end;
        from = end;
    }
    if last == 0 {
        Cow::Borrowed(line)
    } else {
        out.push_str(&line[last..]);
        Cow::Owned(out)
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

/// Long `-p...` flags that are not passwords.
const P_FLAGS: &[&str] = &[
    "print", "printf", "print0", "perm", "path", "prune", "pthread", "pedantic", "pipe", "pie",
    "parents", "preserve", "plain", "progress", "pretty",
];

/// `-pVALUE`: is VALUE a password (not a port, short flags or a long flag)?
fn p_password(rest: &str) -> bool {
    !rest.is_empty()
        && rest != MASK
        && !rest.starts_with('-')
        && !rest.starts_with('=')
        && !rest.bytes().all(|c| c.is_ascii_digit())
        && !(rest.len() <= 4 && rest.bytes().all(|c| c.is_ascii_lowercase()))
        && !P_FLAGS.contains(&rest)
}

fn trimmed_lower(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .to_ascii_lowercase()
}

/// Pass 4: word rules.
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
            .is_some_and(|p| p == "bearer" || p == "basic")
            && token_like(w);
        let after_flag = prev
            .as_deref()
            .is_some_and(|p| p.starts_with("--") && !p.contains('=') && is_secret_key(p))
            && !w.starts_with('-');
        prev = Some(trimmed_lower(w));
        if (after_scheme || after_flag) && !bare.is_empty() && bare != MASK {
            out.push_str(MASK);
            changed = true;
            continue;
        }
        if let Some(p) = w.strip_prefix("-p")
            && p_password(p)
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

/// `/home/<name>` or `/Users/<name>` in one word (not a URL) becomes `~`.
fn home_word(w: &str) -> Cow<'_, str> {
    if w.contains("://") || (!w.contains("/home/") && !w.contains("/Users/")) {
        return Cow::Borrowed(w);
    }
    let mut out = String::with_capacity(w.len());
    let mut i = 0;
    let mut changed = false;
    while i < w.len() {
        let r = &w[i..];
        if let Some(p) = ["/home/", "/Users/"].into_iter().find(|p| r.starts_with(p)) {
            let seg_end = r[p.len()..]
                .find(['/', '"', '\''])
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
        Cow::Borrowed(w)
    }
}

/// Pass 5: home directories, word by word.
fn home_paths(line: &str) -> Cow<'_, str> {
    if !line.contains("/home/") && !line.contains("/Users/") {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut changed = false;
    let mut rest = line;
    while !rest.is_empty() {
        let ws = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..ws]);
        rest = &rest[ws..];
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let w = home_word(&rest[..end]);
        if matches!(w, Cow::Owned(_)) {
            changed = true;
        }
        out.push_str(&w);
        rest = &rest[end..];
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(line)
    }
}

/// Run a pass, keeping the borrow when nothing changed.
fn then<'a>(c: Cow<'a, str>, f: fn(&str) -> Cow<'_, str>) -> Cow<'a, str> {
    match f(&c) {
        Cow::Borrowed(_) => c,
        Cow::Owned(s) => Cow::Owned(s),
    }
}

fn plain(line: &str) -> Cow<'_, str> {
    let c = auth_line(line);
    let c = then(c, pairs);
    let c = then(c, xml);
    let c = then(c, words);
    then(c, home_paths)
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// One round of `%XX` decoding.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decode until nothing changes (at most three rounds, for double encoding).
fn decode_fully(s: &str) -> String {
    let mut cur = s.to_owned();
    for _ in 0..3 {
        let next = percent_decode(&cur);
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

fn line_redact(line: &str) -> Cow<'_, str> {
    if line.contains('%') {
        let dec = decode_fully(line);
        if dec != line
            && let Cow::Owned(masked) = plain(&dec)
        {
            // the secret was only visible decoded: keep the decoded line, masked
            return Cow::Owned(masked);
        }
    }
    plain(line)
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// `secret: |` (or `>`, `|-`, ...): a YAML block value follows. Returns the
/// key line's indent.
fn yaml_block_key(line: &str) -> Option<usize> {
    let t = line.trim_start();
    let key_end =
        t.find(|c: char| !(c.is_ascii() && is_key_byte(c as u8)) && c != '"' && c != '\'')?;
    let key = &t[..key_end];
    let rest = t[key_end..].trim_start();
    let v = rest.strip_prefix(':')?.trim();
    (is_secret_key(key) && is_block_indicator(v)).then(|| indent(line))
}

/// The device scrubber's placeholders as this feed's mask.
fn own_mask(s: &str) -> String {
    ["<secret>", "<private-key>", "<cred>"]
        .iter()
        .fold(s.to_owned(), |s, p| s.replace(p, MASK))
}

/// What a reader can see of a line: not the mask, nor brackets around it.
fn visible(s: &str) -> String {
    s.replace(MASK, "")
        .chars()
        .filter(|c| !"[]{}<>|".contains(*c))
        .collect()
}

/// The device scrubber's password and cookie rules over a masked line.
fn shared_rules(line: Cow<'_, str>) -> Cow<'_, str> {
    let cut = own_mask(&cut_password_values(&line.replace(MASK, "<secret>")));
    if visible(&cut) == visible(&line) {
        line
    } else {
        Cow::Owned(cut)
    }
}

/// A redactor that remembers, per writer, an open private key block.
#[derive(Clone, Debug, Default)]
pub struct Redactor {
    keys: Scrubber,
}

impl Redactor {
    /// A line of a private key, as the device scrubber hides it.
    fn key_line<'a>(&mut self, writer: &str, line: &'a str) -> Cow<'a, str> {
        if !(line.contains("PRIVATE KEY") || self.keys.any_private_key_open()) {
            return Cow::Borrowed(line);
        }
        let out = self.keys.scrub_stream(writer, line);
        if out.redactions.counts.contains_key("private_key") {
            Cow::Owned(own_mask(&out.text))
        } else {
            Cow::Borrowed(line)
        }
    }

    /// The text of one writer with credentials masked, line by line.
    pub fn message<'a>(&mut self, writer: &str, s: &'a str) -> Cow<'a, str> {
        redact(self, writer, s)
    }
}

/// The text with credentials masked, line by line. Idempotent.
pub fn redact_message(s: &str) -> Cow<'_, str> {
    Redactor::default().message("", s)
}

fn redact<'a>(keys: &mut Redactor, writer: &str, s: &'a str) -> Cow<'a, str> {
    let mut out = String::new();
    let mut changed = false;
    // (key indent, still on the block's first line)
    let mut block: Option<(usize, bool)> = None;
    for (n, line) in s.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let keyed = keys.key_line(writer, line);
        let hid_key = matches!(keyed, Cow::Owned(_));
        changed |= hid_key;
        if let Some((ind, first)) = block {
            let content = line.trim();
            if !content.is_empty() && (first || indent(line) > ind) {
                block = Some((ind, false));
                if content != MASK {
                    out.push_str(&line[..indent(line)]);
                    out.push_str(MASK);
                    changed = true;
                } else {
                    out.push_str(line);
                }
                continue;
            }
            block = None;
        }
        let r = match &keyed {
            Cow::Borrowed(line) => {
                mask_behind_names(line, shared_rules(line_redact(line)), MASK, is_secret_key)
            }
            Cow::Owned(hidden) => Cow::Owned(
                mask_behind_names(
                    hidden,
                    shared_rules(line_redact(hidden)),
                    MASK,
                    is_secret_key,
                )
                .into_owned(),
            ),
        };
        if matches!(r, Cow::Owned(_)) {
            changed = true;
        }
        out.push_str(&r);
        if let Some(ind) = yaml_block_key(line) {
            block = Some((ind, true));
        }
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

    /// Every variant of a label in front of a key, as `kora-core` runs them.
    #[test]
    fn no_label_in_front_of_a_key_shows_its_value() {
        let v = ["plover", "Nqy5", "-juniper!"].concat();
        let words = [
            "token",
            "secret",
            "credentials",
            "password",
            "auth",
            "cookie",
            "api_key",
            "signature",
            "jwt",
            "bearer",
            "session_key",
        ];
        let names = [
            "user_token",
            "x-api-key",
            "secret_key",
            "password",
            "clientSecret",
            "DBPASSWORD",
            "pw",
            "db_pass",
            "psk",
        ];
        let quotes = [("\"", "\""), ("'", "'"), ("\\\"", "\\\""), ("", "")];
        let mut shown = Vec::new();
        for word in words {
            for name in names {
                for (open, close) in quotes {
                    for sep in [": ", " = ", "=", ":"] {
                        for end in [close, ""] {
                            let line =
                                format!("bad {word}: {open}{name}{close}{sep}{open}{v}{end}");
                            if redact_message(&line).contains("Nqy5") {
                                shown.push(line);
                            }
                        }
                    }
                }
            }
        }
        assert!(
            shown.is_empty(),
            "{} shown, first: {:?}",
            shown.len(),
            &shown[..shown.len().min(12)]
        );
    }

    /// A label in front of a key: the value behind the key goes too
    /// (FT-1943).
    #[test]
    fn a_label_in_front_of_a_key_still_masks_the_keys_value() {
        let v = ["plover", "Nqy5", "-juniper!"].concat();
        for line in [
            format!("unescaped secret: password = \"{v}\""),
            format!("unescaped secret: password = '{v}"),
            format!("secret: pw: \"{v}\""),
            format!("token: api_key = \"{v}\""),
            format!("signature: password = {v}"),
        ] {
            let out = redact_message(&line).into_owned();
            assert!(!out.contains("Nqy5"), "{out} ({line})");
        }
        for (line, want) in [
            (
                format!("unescaped secret: password = {v}"),
                format!("unescaped secret: {MASK} = {MASK}"),
            ),
            (
                format!("with secret: 'secret_key': '{v}"),
                format!("with secret: '{MASK}': '{MASK}"),
            ),
            (
                format!("invalid token: \"user_token\": \"{v}\""),
                format!("invalid token: \"{MASK}\": \"{MASK}\""),
            ),
        ] {
            assert_eq!(redact_message(&line), want, "{line}");
            assert_eq!(redact_message(&want), want);
        }
    }

    // The shapes of kora-core's tests for FT-1560 and FT-1568, so the two
    // stay in step. The halves of a fake password; neither may be left.
    const A: &str = "Qm7x";
    const B: &str = "Lp2z";

    fn gone(line: &str) {
        let out = redact_message(line);
        assert!(!out.contains(A) && !out.contains(B), "{line} -> {out}");
        assert_eq!(redact_message(&out), out, "not stable: {line}");
    }

    #[test]
    fn shared_short_password_shapes() {
        let v = [A, B].concat();
        for key in [
            "DB_PASS", "db_pass", "dbPass", "DBPASS", "pass", "PASS", "pw", "PW", "psk",
            "wifi_psk", "wifi-psk", "passcode", "PASSCODE",
        ] {
            gone(&format!("{key}={v}"));
            gone(&format!("start {key}: {v} done"));
            gone(&format!("{{\"{key}\":\"{v}\",\"user\":\"bob\"}}"));
        }
        for flag in ["--pass", "--db-pass", "--psk", "--pw", "--passcode"] {
            gone(&format!("tool {flag} {v} --verbose"));
        }
    }

    #[test]
    fn shared_punctuation_and_cookie_shapes() {
        for c in [",", ";", "&", "}", ",;&}"] {
            let v = format!("{A}{c}{B}");
            for key in ["password", "db_pass", "client_secret", "PGPASSWORD", "psk"] {
                gone(&format!("{key}={v}"));
                gone(&format!("{key}: {v}"));
                gone(&format!("login {key}={v} failed"));
                gone(&format!("{key}={c}{A}{B} next"));
            }
        }
        gone(&format!(
            "{{\"msg\":\"login password={A},;}}{B}\",\"user\":\"bob\"}}"
        ));
        gone(&format!(
            "GET /login?user=a&password={A};{B},x&next=home HTTP/1.1"
        ));
        gone(&format!("Password={A};{B};Database=app"));
        for line in [
            format!("Cookie: theme={A}; sid={B}"),
            format!("Set-Cookie: sid={A}; Path=/{B}; HttpOnly"),
            format!("> cookie: a={A}, b={B}"),
            format!("headers: {{ 'set-cookie': [ 'a={A}; Path=/', 'b={B}' ] }}"),
            format!("curl -H \"Cookie: a={A}; b={B}\" http://web.example/x"),
        ] {
            gone(&line);
        }
        assert_eq!(
            redact_message(&format!("password={A},{B} user=bob")),
            format!("password={MASK} user=bob")
        );
    }

    /// A key block, in one message and one line per message.
    #[test]
    fn private_key_blocks_are_hidden() {
        let marker = |w: &str| ["-----", w, " PRIV", "ATE KEY-----"].concat();
        let body = [["Qm7xLp2z"; 8].concat(), ["Wx4R", "b8=="].concat()];
        let lines = [
            marker("BEGIN"),
            body[0].clone(),
            body[1].clone(),
            marker("END"),
        ];
        let out = redact_message(&lines.join("\n")).into_owned();
        for b in &body {
            assert!(!out.contains(b.as_str()), "{out}");
        }
        let mut r = Redactor::default();
        for line in &lines {
            let out = r.message("a", line);
            assert!(!body.iter().any(|b| out.contains(b.as_str())), "{out}");
            // another writer's ordinary line stays
            let other = "worker: request served";
            assert_eq!(r.message("b", other), other);
        }
        assert_eq!(r.message("a", "restarted"), "restarted");
    }

    #[test]
    fn short_password_names_are_whole_parts() {
        let v = ["Qm7x", "Lp2z"].concat();
        for k in [
            "db_pass", "DB_PASS", "dbPass", "psk", "wifi-psk", "pw", "passcode",
        ] {
            let line = format!("{k}={v} next");
            assert_eq!(redact_message(&line), format!("{k}={MASK} next"));
        }
        assert_eq!(redact_message("db_pass=4815"), format!("db_pass={MASK}"));
        // a space still pairs `pw`, and a scheme word does not stand in for
        // the token after it
        assert!(!redact_message(&format!("pw {v}")).contains(&v));
        assert!(!redact_message(&format!("db_pass: Bearer {v}")).contains(&v));
        for line in [
            "bypass: enabled",
            "passed=3",
            "compass: north",
            "first pass: ok",
            "pass=12 fail=0",
            "--- PASS: TestThing (0.00s)",
            "the db_pass value was read",
            "the passcode screen is shown",
        ] {
            assert_eq!(redact_message(line), line);
        }
    }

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

    fn assert_masked(s: &str) {
        let r = redact_message(s);
        assert!(
            !r.contains("SECRET1") && !r.contains("SECRET2") && !r.contains("SEC\\\"RET1"),
            "leaked: {s:?} -> {r:?}"
        );
        assert!(r.contains(MASK), "{s:?} -> {r:?}");
        assert_eq!(redact_message(&r), r, "not stable: {s:?}");
    }

    /// Every leaking sample from both review rounds: none of the SECRET parts
    /// may survive, and the result is stable when redacted again.
    #[test]
    fn leaking_samples_are_masked() {
        let samples = [
            // headers and auth lines
            "Authorization: Bearer SECRET1zz.abc",
            "Authorization:Bearer SECRET1zz",
            "authorization=SECRET1zz9",
            "Authorization: Token SECRET1zz",
            "Authorization: Basic SECRET1zz extra SECRET2",
            "proxy-authorization: Negotiate SECRET1zz",
            r#"{"Authorization":"Bearer SECRET1zz","user":"bob"}"#,
            "bearer SECRET1zz",
            "basic SECRET1zz",
            // URLs, query strings, form bodies
            "GET /cb?code=1&token=SECRET1&state=2",
            "GET /cb?code=1;token=SECRET1;state=2",
            "fetch https://example.test/x?a=1&api_key=SECRET1 failed",
            "user=bob&password=SECRET1&remember=1",
            "params a=1,password=SECRET1,b=2",
            "connect https://u:SECRET1@example.test/x failed",
            "postgres://app:SECRET1@db.example.test:5432/app",
            // JSON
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
            // flags
            "mysql -u app --password SECRET1 db",
            "mysql -u app --password=SECRET1 db",
            "mysql -u app -pSECRET1 db",
            "curl --token SECRET1",
            // several on one line, and on later lines
            "a token=SECRET1 b password=SECRET2",
            "first line\nAuthorization: Bearer SECRET1zz\nlast",
            // round 2: bracketed values
            "password=[SECRET1, SECRET2]",
            r#"{"secret": {"a": "SECRET1", "b": [1, "SECRET2"]}}"#,
            r#"token={"v":"SECRET1"} after"#,
            // round 2: percent-encoding
            "pass%77ord=SECRET1",
            "password%3DSECRET1",
            "api%5Fkey=SECRET1",
            "%22password%22%3A%22SECRET1%22",
            "redirect_uri=https%3A%2F%2Fh%2Fcb%3Faccess_token%3DSECRET1",
            "x=%2570assword%253DSECRET1",
            // round 2: whitespace separators, XML, angle brackets, empty quotes
            "password\tSECRET1",
            "passwd SECRET1",
            "<password>SECRET1</password>",
            "<auth><api_key>SECRET1</api_key></auth>",
            "password: <SECRET1>",
            "token='' SECRET1",
            "password\u{a0}=\u{a0}SECRET1",
            "password\u{3000}=\u{3000}SECRET1",
            // round 2: YAML block values
            "secret: |\nSECRET1",
            "creds:\n  password: |\n    SECRET1\n    SECRET2\nnext: ok",
            "token: >-\n  SECRET1",
        ];
        for s in samples {
            assert_masked(s);
        }
        // known token formats, built at run time so no token-shaped literal
        // sits in the source (push protection would refuse it)
        let j = |a: &str, b: &str| format!("{a}{b}");
        for s in [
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
        ] {
            assert_masked(&s);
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
                "Authorization: Bearer abc.def.ghi",
                format!("Authorization: {MASK}"),
            ),
            (
                "https://u:pw@example.test/x",
                format!("https://u:{MASK}@example.test/x"),
            ),
            ("mysql -pS3cret", format!("mysql -p{MASK}")),
            ("password=[a, b] next", format!("password=[{MASK}] next")),
            (
                "<password>x</password>",
                format!("<password>{MASK}</password>"),
            ),
            (
                "secret: |\n  a\n  b\nnext: 1",
                format!("secret: |\n  {MASK}\n  {MASK}\nnext: 1"),
            ),
            ("pass%77ord=x", format!("password={MASK}")),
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

    /// Ordinary lines from both review rounds: untouched, and not copied.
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
            // round 2: no mangling
            "bearer of bad news",
            "basic auth disabled",
            "max_tokens=4096 tokens=12 pass=2 sid=7",
            "authorization: failed for user",
            "authorization denied",
            "authorization: Rejected for user",
            "cp -pr a b",
            "ssh -p2222 host",
            "mkdir -pv dir",
            "see https://example.test/home/someone/page",
            "50% done, 100%",
            "rate 5%25 ok",
        ] {
            assert!(
                matches!(redact_message(s), Cow::Borrowed(_)),
                "{s:?} -> {:?}",
                redact_message(s)
            );
        }
    }
}
