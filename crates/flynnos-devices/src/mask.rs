//! The masker (devices.md §9.3): secret values never reach MCP output, the
//! ledger or the logs.
//!
//! Two layers, both run **before** any text is cut to size:
//! - exact values: every live secret, and every value rotated out in the
//!   last days (a leaked old token is still a token);
//! - detectors: private-key blocks, `Bearer` tokens, well-known token
//!   prefixes, and long high-entropy words. Hashes (hex) are not masked.
//!
//! A hit becomes [`MASK`]. The masker is a guard against mistakes and leaks
//! through device output; it is not a boundary against root on ARCADE
//! (devices.md §1.1).

use serde_json::Value;

/// What a masked value becomes.
pub const MASK: &str = "[masked]";

/// The shortest word the entropy detector looks at.
const ENTROPY_MIN_LEN: usize = 32;
/// Bits per character above which a long word is taken for a secret. Random
/// base64 has about 4.7; hex hashes at most 4.0; long identifiers about 3.9.
const ENTROPY_MIN_BITS: f64 = 4.3;

const PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "AKIA",
    "sk-",
    "eyJ",
];

/// Masks secrets in text and JSON.
#[derive(Clone, Debug, Default)]
pub struct Masker {
    /// longest first, so a value that contains another is masked whole
    exact: Vec<String>,
}

impl Masker {
    /// A masker for these exact values (empty ones are ignored).
    pub fn new(values: impl IntoIterator<Item = String>) -> Masker {
        let mut exact: Vec<String> = values.into_iter().filter(|v| !v.is_empty()).collect();
        exact.sort_by_key(|v| std::cmp::Reverse(v.len()));
        exact.dedup();
        Masker { exact }
    }

    /// Does `s` hold a secret (an exact value or a detector hit)?
    pub fn hits(&self, s: &str) -> bool {
        self.text(s) != s
    }

    /// `s` with every secret replaced by [`MASK`].
    pub fn text(&self, s: &str) -> String {
        let mut out = s.to_owned();
        for v in &self.exact {
            if out.contains(v.as_str()) {
                out = out.replace(v.as_str(), MASK);
            }
        }
        let out = pem(&out);
        words(&out)
    }

    /// Text that was cut short somewhere (output over its size limit): drop
    /// from its end any start of a known secret value, because the rest of
    /// the value was cut off and cannot be matched. Call it after [`text`].
    pub fn trim_partial_tail(&self, s: &str) -> String {
        let mut keep = s.len();
        for v in &self.exact {
            let max = v.len().saturating_sub(1).min(s.len());
            for k in (1..=max).rev() {
                if v.is_char_boundary(k) && s.is_char_boundary(s.len() - k) && s.ends_with(&v[..k])
                {
                    keep = keep.min(s.len() - k);
                    break;
                }
            }
        }
        s[..keep].to_owned()
    }

    /// [`text`](Self::text) for `s` whose start was cut off somewhere, with
    /// everything gone that may be the rest of a secret: no detector knows a
    /// secret by its end. The first line goes too when it ends within `look`
    /// bytes (else its first two words, for `Bearer <token>`): it is
    /// not whole.
    pub fn text_cut_at_start(&self, s: &str, look: usize) -> String {
        let s = self.text(&s[self.cut_secret_len(s)..]);
        if s.starts_with(MASK) {
            return s;
        }
        let mut near = look.min(s.len());
        while !s.is_char_boundary(near) {
            near -= 1;
        }
        let spaces = || s[..near].match_indices(char::is_whitespace);
        let at = match s[..near].find('\n').or(spaces().nth(1).map(|(i, _)| i)) {
            Some(i) => i + s[i..].chars().next().map_or(0, char::len_utf8),
            // one word longer than `look` is no token
            None if s.len() > near => near,
            None => s
                .find(|c| !(word_char(c) || matches!(c, '.' | '=')))
                .unwrap_or(s.len()),
        };
        s[at..].to_owned()
    }

    /// How much of the start of `s` is the rest of a known value or of a
    /// private-key block that began before it.
    fn cut_secret_len(&self, s: &str) -> usize {
        let mut cut = pem_rest(s);
        for v in &self.exact {
            let rest = v.char_indices().skip(1).map(|(i, _)| &v[i..]);
            if let Some(r) = rest.into_iter().find(|r| s.starts_with(r)) {
                cut = cut.max(r.len());
            }
        }
        // never cut into a whole value: its rest would no longer match
        while let Some(end) = self.exact.iter().find_map(|v| {
            s.match_indices(v.as_str())
                .map(|(i, _)| (i, i + v.len()))
                .take_while(|(i, _)| *i < cut)
                .find(|(_, e)| *e > cut)
                .map(|(_, e)| e)
        }) {
            cut = end;
        }
        cut
    }

    /// `v` with every string (and object key) masked.
    pub fn json(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.text(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.json(x)).collect()),
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, x)| (self.text(k), self.json(x)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
}

/// Private-key blocks: from `-----BEGIN ... PRIVATE KEY-----` (or PGP's
/// `-----BEGIN PGP PRIVATE KEY BLOCK-----`) to the matching END line, or to
/// the end of the text if it is cut short.
fn pem(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("-----BEGIN ") {
        let after = &rest[i + 11..];
        let Some(j) = after.find("-----") else { break };
        // `... PRIVATE KEY` (PEM, OpenSSH) and `PGP PRIVATE KEY BLOCK` (PGP armor)
        let label = &after[..j];
        if !(label.ends_with("PRIVATE KEY") || label.ends_with("PRIVATE KEY BLOCK")) {
            out.push_str(&rest[..i + 11]);
            rest = after;
            continue;
        }
        out.push_str(&rest[..i]);
        out.push_str(MASK);
        let tail = &after[j + 5..];
        rest = match tail.find("-----END ") {
            Some(k) => {
                let e = &tail[k + 9..];
                match e.find("-----") {
                    Some(m) => &e[m + 5..],
                    None => "",
                }
            }
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// The length of a private-key block's rest at the start of `s`: up to its
/// END line, when no BEGIN comes before that.
fn pem_rest(s: &str) -> usize {
    const END: &str = "-----END ";
    for (i, _) in s.match_indices(END) {
        let label = &s[i + END.len()..];
        let Some(j) = label.find("-----") else { break };
        let l = &label[..j];
        if l.ends_with("PRIVATE KEY") || l.ends_with("PRIVATE KEY BLOCK") {
            let begun = pem(&s[..i]) != s[..i];
            return if begun { 0 } else { i + END.len() + j + 5 };
        }
    }
    0
}

fn word_char(c: char) -> bool {
    // + and / are base64's own characters (`=` is its padding: see `words`)
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/')
}

fn entropy(w: &str) -> f64 {
    let mut counts = std::collections::BTreeMap::new();
    for b in w.bytes() {
        *counts.entry(b).or_insert(0usize) += 1;
    }
    let n = w.len() as f64;
    -counts
        .values()
        .map(|c| {
            let p = *c as f64 / n;
            p * p.log2()
        })
        .sum::<f64>()
}

fn looks_secret(w: &str) -> bool {
    if w.len() >= 16 && PREFIXES.iter().any(|p| w.starts_with(p)) {
        return true;
    }
    if w.len() < ENTROPY_MIN_LEN {
        return false;
    }
    let has = |f: fn(&char) -> bool| w.chars().any(|c| f(&c));
    let classes = [
        has(char::is_ascii_lowercase),
        has(char::is_ascii_uppercase),
        has(char::is_ascii_digit),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    // a digit too: random secrets have one, long identifiers and prose do not
    has(char::is_ascii_digit) && classes >= 2 && entropy(w) >= ENTROPY_MIN_BITS
}

/// Bearer tokens, prefixed tokens (a JWT is `eyJ...` with dots) and long
/// high-entropy words.
fn words(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let b: Vec<(usize, char)> = s.char_indices().collect();
    let lower = s.to_ascii_lowercase();
    while i < b.len() {
        let (pos, c) = b[i];
        if !(word_char(c) || c == '.') {
            out.push(c);
            i += 1;
            continue;
        }
        // the maximal run of word characters, and dots (for JWT)
        let mut j = i;
        while j < b.len() && (word_char(b[j].1) || b[j].1 == '.') {
            j += 1;
        }
        // base64 padding belongs to the word; a `key=` before one does not
        let mut pad = 0;
        while pad < 2 && b.get(j).is_some_and(|x| x.1 == '=') {
            j += 1;
            pad += 1;
        }
        let end = b.get(j).map_or(s.len(), |x| x.0);
        let run = &s[pos..end];
        // a path is not one word: judge its parts, like dotted names
        let pathlike = run.starts_with(['/', '.', '~']) || run.contains("//");
        // `Bearer <token>`: mask the token whatever it looks like
        let after_bearer = pos >= 7 && lower[..pos].ends_with("bearer ");
        let dotted_ok = run.starts_with("eyJ") && run.matches('.').count() >= 2;
        let secret = if after_bearer {
            run.len() >= 16
        } else if dotted_ok {
            true
        } else if run.contains('.') || pathlike {
            // dots and slashes split ordinary words and paths: judge each piece
            let mut pieces = String::new();
            let mut piece = String::new();
            let flush = |piece: &mut String, pieces: &mut String| {
                pieces.push_str(if looks_secret(piece) { MASK } else { piece });
                piece.clear();
            };
            for c in run.chars() {
                if matches!(c, '.' | '/') || (pathlike && c == '=') {
                    flush(&mut piece, &mut pieces);
                    pieces.push(c);
                } else {
                    piece.push(c);
                }
            }
            flush(&mut piece, &mut pieces);
            out.push_str(&pieces);
            i = j;
            continue;
        } else {
            looks_secret(run)
        };
        out.push_str(if secret { MASK } else { run });
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_secret_cut_off_at_the_end_is_trimmed() {
        let m = Masker::new(["swordfish-0123456789".to_owned()]);
        assert_eq!(m.trim_partial_tail("ok swordfish-0123"), "ok ");
        assert_eq!(m.trim_partial_tail("ok swordfi"), "ok ");
        assert_eq!(m.trim_partial_tail("nothing here"), "nothing here");
        assert_eq!(m.trim_partial_tail("ends in s"), "ends in ");
    }

    #[test]
    fn a_secret_cut_off_at_the_start_is_dropped() {
        let m = Masker::new(["swordfish-0123456789".to_owned(), "9-lives-cat".to_owned()]);
        assert_eq!(m.text_cut_at_start("456789 a\nok\n", 100), "ok\n");
        // no line ends nearby: the rest of the value goes, and two words
        assert_eq!(m.text_cut_at_start("456789 a b c", 100), "b c");
        // a whole value that starts where another could end stays masked
        assert_eq!(m.text_cut_at_start("9-lives-cat x", 100), " x");
        // the end of a private key whose BEGIN line was cut off
        let k = "QUJD\nREVG\n-----END OPENSSH PRIVATE KEY-----\nafter\n";
        assert_eq!(m.text_cut_at_start(k, 100), "after\n");
        // a whole key later on is masked as ever
        let k = "x\n-----BEGIN RSA PRIVATE KEY-----\nQUJD\n-----END RSA PRIVATE KEY-----\nafter\n";
        assert_eq!(m.text_cut_at_start(k, 100), "[masked]\nafter\n");
    }

    #[test]
    fn base64_with_slashes_and_padding_is_one_word() {
        let m = Masker::default();
        let b64 = "dGhpcyBpcyBhIHNlY3JldCt3aXRoL3NsYXNoZXM5Mg1/Z0hx+Yz9QwErT7==";
        assert_eq!(m.text(&format!("key: {b64} end")), "key: [masked] end");
        // ordinary paths and sentences are left alone
        let p = "/var/lib/docker/overlay2/merged and /usr/local/bin/flynnos-run ops";
        assert_eq!(m.text(p), p);
    }

    #[test]
    fn exact_values_are_masked_longest_first() {
        let m = Masker::new(["hunter2hunter2".to_owned(), "hunter2".to_owned()]);
        assert_eq!(m.text("pw=hunter2hunter2!"), "pw=[masked]!");
        assert_eq!(m.text("x hunter2 y"), "x [masked] y");
        assert!(m.hits("hunter2"));
        assert!(!m.hits("nothing here"));
    }

    #[test]
    fn json_strings_and_keys_are_masked_everywhere() {
        let m = Masker::new(["s3cr3t-value".to_owned()]);
        let v =
            json!({"a": ["x s3cr3t-value"], "s3cr3t-value": 1, "n": 2, "b": {"c": "s3cr3t-value"}});
        let o = m.json(&v);
        assert_eq!(o["a"][0], "x [masked]");
        assert_eq!(o["[masked]"], 1);
        assert_eq!(o["b"]["c"], "[masked]");
        assert_eq!(o["n"], 2);
        assert!(!o.to_string().contains("s3cr3t"));
    }

    #[test]
    fn private_key_blocks_go_whole_or_to_the_end_when_cut() {
        let m = Masker::default();
        let k = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAB3NzaC1yc2EAAAADAQABAAABAQC7\n-----END OPENSSH PRIVATE KEY-----\nafter";
        assert_eq!(m.text(k), "before\n[masked]\nafter");
        let cut = "x -----BEGIN RSA PRIVATE KEY-----\nMIIEow";
        assert_eq!(m.text(cut), "x [masked]");
        let pgp = "a\n-----BEGIN PGP PRIVATE KEY BLOCK-----\n\nlQOYBGXabc\n=AbCd\n-----END PGP PRIVATE KEY BLOCK-----\nb";
        assert_eq!(m.text(pgp), "a\n[masked]\nb");
        let pgp_cut = "x -----BEGIN PGP PRIVATE KEY BLOCK-----\nlQOYBGX";
        assert_eq!(m.text(pgp_cut), "x [masked]");
        let pgp_pub =
            "-----BEGIN PGP PUBLIC KEY BLOCK-----\nmQ\n-----END PGP PUBLIC KEY BLOCK-----";
        assert_eq!(m.text(pgp_pub), pgp_pub);
        // a public key or certificate is not a secret
        let p = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----";
        assert_eq!(m.text(p), p);
    }

    #[test]
    fn tokens_are_found_by_shape() {
        let m = Masker::default();
        assert_eq!(
            m.text("Authorization: Bearer abcDEF123456ghiJKL789"),
            "Authorization: Bearer [masked]"
        );
        assert_eq!(
            m.text("token ghp_abcdefghijklmnopqrstuvwxyz0123456789 ok"),
            "token [masked] ok"
        );
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r";
        assert_eq!(m.text(&format!("t={jwt};")), "t=[masked];");
        // a long random-looking word
        let rnd = "q8Zk3Vb7Lm2Xc9Rt5Yw1Hn6Jd4Fs0GpAeUoIiBy";
        assert_eq!(m.text(&format!("key {rnd}")), "key [masked]");
    }

    #[test]
    fn ordinary_text_hashes_paths_and_identifiers_are_left_alone() {
        let m = Masker::default();
        for s in [
            "disk /dev/mapper/vg0-root 41% used",
            "sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            "/usr/lib/x86_64-linux-gnu/libLongNameForSomeSharedLibrary.so.1.2.3",
            "ThisIsAVeryLongCamelCaseIdentifierNameForAFunction",
            "commit 3f786850e387550fdab836ed7e6dc881de23001b",
            "the quick brown fox",
        ] {
            assert_eq!(m.text(s), s, "{s}");
        }
    }
}
