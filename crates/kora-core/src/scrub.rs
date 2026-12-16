//! The scrubber: removes secrets and private details from a log line before
//! anything leaves a device (design v2 section 3, step 2).
//!
//! What it removes, in this order:
//!
//! 1. terminal escape sequences and other control characters (tab and
//!    newline are kept);
//! 2. private key blocks (`-----BEGIN ... PRIVATE KEY-----` to its end, or
//!    to the end of the text when the block is cut off);
//! 3. credentials in URLs (`scheme://user:pass@`);
//! 4. JSON Web Tokens, GitHub tokens, AWS access key ids, Slack tokens and
//!    `sk-` style API keys;
//! 5. `Bearer` and `Basic` authorisation values;
//! 6. `password=`, `token:`, `api_key=` and similar key/value pairs (the key
//!    stays, the value goes);
//! 7. e-mail addresses;
//! 8. user names in home paths (`/home/<user>`, `/Users/<user>`);
//! 9. IPv6 and IPv4 addresses, each replaced by a placeholder that is
//!    stable for the life of the [`Scrubber`] (`<ip4:1>`, `<ip6:2>`), so
//!    "the same address again" is still visible; loopback and unspecified
//!    addresses are kept;
//! 10. MAC addresses;
//! 11. long high-entropy strings (mixed case and digits, 24+ characters).
//!
//! It is safe on hostile input: the input is capped at
//! [`ScrubConfig::max_bytes`] before anything else, invalid UTF-8 is
//! decoded lossily, and every pattern runs on the regex crate, which never
//! backtracks (linear time in the input).

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;

use regex::{Captures, Regex};

/// Scrubber settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrubConfig {
    /// Input longer than this is cut, and the output says how much was cut.
    pub max_bytes: usize,
    /// Most distinct addresses given a numbered placeholder per run; after
    /// that every new address becomes `<ip4:many>` / `<ip6:many>`.
    pub max_addresses: usize,
}

impl Default for ScrubConfig {
    fn default() -> Self {
        ScrubConfig {
            max_bytes: 16 * 1024,
            max_addresses: 4096,
        }
    }
}

/// What the scrubber removed from one line, by kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redactions {
    /// Count per kind (`private_key`, `url_credentials`, `jwt`, `github`,
    /// `aws`, `slack`, `api_key`, `auth_header`, `key_value`, `email`,
    /// `home_path`, `ipv4`, `ipv6`, `mac`, `high_entropy`, `escape`).
    pub counts: BTreeMap<&'static str, u32>,
}

impl Redactions {
    fn add(&mut self, kind: &'static str, n: u32) {
        if n > 0 {
            *self.counts.entry(kind).or_insert(0) += n;
        }
    }

    /// Total number of things removed.
    pub fn total(&self) -> u32 {
        self.counts.values().sum()
    }
}

/// One scrubbed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scrubbed {
    /// The clean text.
    pub text: String,
    /// How many input bytes were cut off the end (0 when none).
    pub truncated_bytes: usize,
    /// What was removed.
    pub redactions: Redactions,
}

struct Patterns {
    ansi: Regex,
    private_key: Regex,
    private_key_open: Regex,
    url_creds: Regex,
    jwt: Regex,
    github: Regex,
    aws: Regex,
    slack: Regex,
    sk: Regex,
    auth_header: Regex,
    key_value: Regex,
    email: Regex,
    home: Regex,
    ipv6_candidate: Regex,
    ipv4: Regex,
    mac: Regex,
    long_token: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        // These patterns are fixed and tested; a failure to compile is a
        // programming error caught by every test run.
        let r = |s: &str| Regex::new(s).expect("scrubber pattern compiles");
        Patterns {
            // CSI, OSC (ended by BEL or ST) and two-byte escapes.
            ansi: r(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)?|\x1b[@-_]?"),
            private_key: r(
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
            ),
            private_key_open: r(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*"),
            url_creds: r(r"(?i)\b([a-z][a-z0-9+.\-]{0,15}://)[^/\s:@]{1,256}:[^/\s@]{1,256}@"),
            jwt: r(r"\beyJ[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]{4,}"),
            github: r(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,255}|github_pat_[A-Za-z0-9_]{20,255})\b"),
            aws: r(r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA)[A-Z0-9]{16}\b"),
            slack: r(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}"),
            sk: r(r"\bsk-[A-Za-z0-9_\-]{20,}"),
            auth_header: r(r"(?i)\b(bearer|basic)(\s+)[A-Za-z0-9._~+/=\-]{8,}"),
            key_value: r(
                r#"(?i)\b((?:[a-z0-9_\-]*_)?(?:password|passwd|passphrase|pwd|secret|token|api[_\-]?key|apikey|access[_\-]?key|private[_\-]?key|client[_\-]?secret|auth|credentials?|session[_\-]?id|cookie))(["']?\s*[:=]\s*["']?)([^\s"'&,;}]+)"#,
            ),
            email: r(r"\b[A-Za-z0-9._%+\-]{1,64}@[A-Za-z0-9\-]{1,63}(?:\.[A-Za-z0-9\-]{1,63})*\.[A-Za-z]{2,24}\b"),
            home: r(r"(/home/|/Users/|/var/home/|[A-Za-z]:\\Users\\)([^/\\\s:]+)"),
            ipv6_candidate: r(r"[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,7}(?:%[A-Za-z0-9_.\-]{1,16})?"),
            ipv4: r(r"\b(?:\d{1,3}\.){3}\d{1,3}\b"),
            mac: r(r"\b[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5}\b"),
            long_token: r(r"[A-Za-z0-9+/=_\-]{24,}"),
        }
    })
}

/// The scrubber. Keep one per run (per Tentacle process) so address
/// placeholders stay stable; [`Scrubber::scrub`] is deterministic for a
/// given sequence of inputs.
#[derive(Debug, Clone, Default)]
pub struct Scrubber {
    config: ScrubConfig,
    v4: BTreeMap<String, usize>,
    v6: BTreeMap<String, usize>,
}

impl Scrubber {
    /// A scrubber with default settings.
    pub fn new() -> Scrubber {
        Scrubber::with_config(ScrubConfig::default())
    }

    /// A scrubber with these settings.
    pub fn with_config(config: ScrubConfig) -> Scrubber {
        // Compile the patterns now, not on the first line.
        let _ = patterns();
        Scrubber {
            config,
            v4: BTreeMap::new(),
            v6: BTreeMap::new(),
        }
    }

    /// Scrub raw bytes (they may be invalid UTF-8, huge, or full of escapes).
    pub fn scrub_bytes(&mut self, input: &[u8]) -> Scrubbed {
        let cap = self.config.max_bytes.min(input.len());
        let truncated_bytes = input.len() - cap;
        let text = String::from_utf8_lossy(&input[..cap]).into_owned();
        self.scrub_inner(text, truncated_bytes)
    }

    /// Scrub a string.
    pub fn scrub(&mut self, input: &str) -> Scrubbed {
        self.scrub_bytes(input.as_bytes())
    }

    /// Scrub and return just the text.
    pub fn clean(&mut self, input: &str) -> String {
        self.scrub(input).text
    }

    fn scrub_inner(&mut self, text: String, truncated_bytes: usize) -> Scrubbed {
        let p = patterns();
        let mut red = Redactions::default();

        // 1. escapes and control characters.
        let mut n = 0u32;
        let mut s = p
            .ansi
            .replace_all(&text, |_: &Captures| {
                n += 1;
                ""
            })
            .into_owned();
        red.add("escape", n);
        if s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            s = s
                .chars()
                .map(|c| {
                    if c.is_control() && c != '\n' && c != '\t' {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
        }

        // 2. private key blocks, closed then cut-off.
        s = replace_count(&p.private_key, &s, "<private-key>", "private_key", &mut red);
        s = replace_count(
            &p.private_key_open,
            &s,
            "<private-key>",
            "private_key",
            &mut red,
        );

        // 3. URL credentials (keep the scheme).
        let mut n = 0u32;
        s = p
            .url_creds
            .replace_all(&s, |c: &Captures| {
                n += 1;
                format!("{}<cred>@", &c[1])
            })
            .into_owned();
        red.add("url_credentials", n);

        // 4. known token shapes.
        s = replace_count(&p.jwt, &s, "<jwt>", "jwt", &mut red);
        s = replace_count(&p.github, &s, "<github-token>", "github", &mut red);
        s = replace_count(&p.aws, &s, "<aws-key>", "aws", &mut red);
        s = replace_count(&p.slack, &s, "<slack-token>", "slack", &mut red);
        s = replace_count(&p.sk, &s, "<api-key>", "api_key", &mut red);

        // 5. Authorization values.
        let mut n = 0u32;
        s = p
            .auth_header
            .replace_all(&s, |c: &Captures| {
                n += 1;
                format!("{}{}<secret>", &c[1], &c[2])
            })
            .into_owned();
        red.add("auth_header", n);

        // 6. key = value secrets (keep the key).
        let mut n = 0u32;
        s = p
            .key_value
            .replace_all(&s, |c: &Captures| {
                if c[3].starts_with('<') {
                    // Already a placeholder from an earlier step.
                    return c[0].to_string();
                }
                n += 1;
                format!("{}{}<secret>", &c[1], &c[2])
            })
            .into_owned();
        red.add("key_value", n);

        // 7. e-mail addresses.
        s = replace_count(&p.email, &s, "<email>", "email", &mut red);

        // 8. home paths.
        let mut n = 0u32;
        s = p
            .home
            .replace_all(&s, |c: &Captures| {
                if &c[2] == "<user>" || &c[2] == "Shared" {
                    return c[0].to_string();
                }
                n += 1;
                format!("{}<user>", &c[1])
            })
            .into_owned();
        red.add("home_path", n);

        // 9. addresses, IPv6 first (an IPv4-mapped IPv6 contains dots).
        let mut n6 = 0u32;
        let max = self.config.max_addresses;
        let v6 = &mut self.v6;
        s = p
            .ipv6_candidate
            .replace_all(&s, |c: &Captures| {
                let m = &c[0];
                let bare = m.split('%').next().unwrap_or(m);
                match bare.parse::<Ipv6Addr>() {
                    Ok(a) if !a.is_loopback() && !a.is_unspecified() => {
                        n6 += 1;
                        placeholder("ip6", &a.to_string(), v6, max)
                    }
                    _ => m.to_string(),
                }
            })
            .into_owned();
        red.add("ipv6", n6);
        let mut n4 = 0u32;
        let v4 = &mut self.v4;
        s = p
            .ipv4
            .replace_all(&s, |c: &Captures| {
                let m = &c[0];
                match m.parse::<Ipv4Addr>() {
                    Ok(a) if !a.is_loopback() && !a.is_unspecified() => {
                        n4 += 1;
                        placeholder("ip4", &a.to_string(), v4, max)
                    }
                    _ => m.to_string(),
                }
            })
            .into_owned();
        red.add("ipv4", n4);

        // 10. MAC addresses.
        s = replace_count(&p.mac, &s, "<mac>", "mac", &mut red);

        // 11. long high-entropy strings.
        let mut n = 0u32;
        s = p
            .long_token
            .replace_all(&s, |c: &Captures| {
                let m = &c[0];
                if looks_secret(m) {
                    n += 1;
                    "<secret>".to_string()
                } else {
                    m.to_string()
                }
            })
            .into_owned();
        red.add("high_entropy", n);

        if truncated_bytes > 0 {
            s.push_str(&format!(" [truncated {truncated_bytes} bytes]"));
        }
        Scrubbed {
            text: s,
            truncated_bytes,
            redactions: red,
        }
    }
}

fn replace_count(
    re: &Regex,
    s: &str,
    with: &str,
    kind: &'static str,
    red: &mut Redactions,
) -> String {
    let mut n = 0u32;
    let out = re
        .replace_all(s, |_: &Captures| {
            n += 1;
            with.to_string()
        })
        .into_owned();
    red.add(kind, n);
    out
}

fn placeholder(kind: &str, addr: &str, map: &mut BTreeMap<String, usize>, max: usize) -> String {
    if let Some(i) = map.get(addr) {
        return format!("<{kind}:{i}>");
    }
    if map.len() >= max {
        return format!("<{kind}:many>");
    }
    let i = map.len() + 1;
    map.insert(addr.to_string(), i);
    format!("<{kind}:{i}>")
}

/// Shannon entropy in bits per character.
pub fn entropy(s: &str) -> f64 {
    let mut counts = [0u32; 256];
    let mut n = 0u32;
    for b in s.bytes() {
        counts[usize::from(b)] += 1;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    let n = f64::from(n);
    counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| {
            let p = f64::from(*c) / n;
            -p * p.log2()
        })
        .sum()
}

/// Does a long token look like a secret? It needs upper case, lower case
/// and digits, and high entropy. Lower-case hex (hashes, container ids,
/// UUIDs) and ordinary words do not qualify.
pub fn looks_secret(tok: &str) -> bool {
    if tok.len() < 24 {
        return false;
    }
    let upper = tok.bytes().any(|b| b.is_ascii_uppercase());
    let lower = tok.bytes().any(|b| b.is_ascii_lowercase());
    let digit = tok.bytes().any(|b| b.is_ascii_digit());
    upper && lower && digit && entropy(tok) >= 3.8
}
