//! Link ends: item ids and the external namespaces.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// One end of a link, in its canonical form.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ref {
    /// `FT-7`: a prefix of one to three capital letters and a number.
    Item { prefix: String, num: u64 },
    /// `url:https://example.com/x`, stored as given, never checked.
    Url(String),
    /// `gh:owner/repo#12`, stored as given, never checked.
    Gh { repo: String, n: u64 },
    /// `blob:sha256:<64 hex>`.
    Blob(String),
}

/// Why a string is not a link end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefError(pub String);

impl fmt::Display for RefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

const MAX_URL: usize = 2000;

impl Ref {
    pub fn item(prefix: &str, num: u64) -> Ref {
        Ref::Item {
            prefix: prefix.to_owned(),
            num,
        }
    }

    /// Parse the canonical text of a link end.
    pub fn parse(s: &str) -> Result<Ref, RefError> {
        let bad = |why: &str| RefError(format!("{s:?} is not a link end: {why}"));
        if let Some(rest) = s.strip_prefix("url:") {
            if rest.is_empty() || rest.len() > MAX_URL {
                return Err(bad("a url is 1 to 2000 characters"));
            }
            if !(rest.starts_with("https://") || rest.starts_with("http://")) {
                return Err(bad("a url starts with http:// or https://"));
            }
            if rest.chars().any(|c| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(c, '<' | '>' | '"' | '\'' | '`')
                    || is_invisible_format(c)
            }) {
                return Err(bad(
                    "a url has no spaces, control or invisible characters, or any of < > \" ' `",
                ));
            }
            return Ok(Ref::Url(rest.to_owned()));
        }
        if let Some(rest) = s.strip_prefix("gh:") {
            let Some((repo, n)) = rest.split_once('#') else {
                return Err(bad("use gh:owner/repo#number"));
            };
            let ok_part = |p: &str| {
                !p.is_empty()
                    && p.len() <= 100
                    && p.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
            };
            let parts: Vec<&str> = repo.split('/').collect();
            if parts.len() != 2
                || !ok_part(parts[0])
                || !ok_part(parts[1])
                || parts.iter().any(|p| *p == "." || *p == "..")
            {
                return Err(bad("use gh:owner/repo#number"));
            }
            let n = parse_num(n).ok_or_else(|| bad("the number after # is a positive integer"))?;
            return Ok(Ref::Gh {
                repo: repo.to_owned(),
                n,
            });
        }
        if let Some(rest) = s.strip_prefix("blob:") {
            let Some(hex) = rest.strip_prefix("sha256:") else {
                return Err(bad("use blob:sha256:<64 hex characters>"));
            };
            if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(bad("use blob:sha256:<64 lowercase hex characters>"));
            }
            return Ok(Ref::Blob(hex.to_owned()));
        }
        let Some((p, n)) = s.rsplit_once('-') else {
            return Err(bad("expected an item id like FT-12, url:, gh: or blob:"));
        };
        if !(1..=3).contains(&p.len()) || !p.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(bad("expected an item id like FT-12, url:, gh: or blob:"));
        }
        let num = parse_num(n).ok_or_else(|| bad("the number after - is a positive integer"))?;
        Ok(Ref::Item {
            prefix: p.to_owned(),
            num,
        })
    }

    /// The namespace name: the id prefix for an item, else `url`, `gh`, `blob`.
    pub fn namespace(&self) -> &str {
        match self {
            Ref::Item { prefix, .. } => prefix,
            Ref::Url(_) => "url",
            Ref::Gh { .. } => "gh",
            Ref::Blob(_) => "blob",
        }
    }

    /// Is this end outside the item store? (`url:` and `gh:` are stored as
    /// given and marked unverified.)
    pub fn is_external(&self) -> bool {
        !matches!(self, Ref::Item { .. })
    }

    pub fn is_item(&self) -> bool {
        matches!(self, Ref::Item { .. })
    }
}

/// Format characters that are invisible or reorder text (bidi controls, zero
/// width, soft hyphen, BOM): not allowed in a stored url.
pub fn is_invisible_format(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}')
}

fn parse_num(n: &str) -> Option<u64> {
    if n.is_empty() || n.len() > 15 || !n.bytes().all(|b| b.is_ascii_digit()) || n.starts_with('0')
    {
        return None;
    }
    n.parse().ok()
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ref::Item { prefix, num } => write!(f, "{prefix}-{num}"),
            Ref::Url(u) => write!(f, "url:{u}"),
            Ref::Gh { repo, n } => write!(f, "gh:{repo}#{n}"),
            Ref::Blob(h) => write!(f, "blob:sha256:{h}"),
        }
    }
}

impl Serialize for Ref {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Ref {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Ref, D::Error> {
        let s = String::deserialize(d)?;
        Ref::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// Does a link end exist right now?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Existence {
    Exists,
    /// soft-deleted (`void`): hidden, still stored
    Voided,
    Missing,
    /// outside the store, never checked
    Unverified,
}

/// How a namespace answers about its members. The store implements it over
/// its read model; a test can implement it over a map.
pub trait Resolve {
    fn resolve(&self, r: &Ref) -> Existence;
    /// A short label for listings, if the namespace has one.
    fn title(&self, _r: &Ref) -> Option<String> {
        None
    }
}

/// Why a namespace cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotSupported {
    pub namespace: String,
    pub message: String,
}

/// The namespaces a link may point into: the id prefix of every registered
/// plugin, plus `url:` and `gh:` (external, no plugin needed) and `blob:`
/// once the blob store is registered. A link into any other namespace is
/// refused as `not_supported` until its plugin registers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Namespaces {
    /// prefix -> the plugin that owns it
    items: BTreeMap<String, String>,
    blob: bool,
}

impl Namespaces {
    pub fn new() -> Self {
        Namespaces::default()
    }

    /// Register an item prefix for `plugin`. Registering the same pair again
    /// is fine; a prefix another plugin owns is refused.
    pub fn register(&mut self, prefix: &str, plugin: &str) -> Result<(), String> {
        match self.items.get(prefix) {
            Some(p) if p != plugin => Err(format!("prefix {prefix} belongs to plugin {p}")),
            _ => {
                self.items.insert(prefix.to_owned(), plugin.to_owned());
                Ok(())
            }
        }
    }

    /// Register the `blob:` namespace (the blob store plugin).
    pub fn register_blob(&mut self) {
        self.blob = true;
    }

    pub fn is_registered(&self, prefix: &str) -> bool {
        self.items.contains_key(prefix)
    }

    pub fn plugin_of(&self, prefix: &str) -> Option<&str> {
        self.items.get(prefix).map(String::as_str)
    }

    pub fn prefixes(&self) -> impl Iterator<Item = &str> {
        self.items.keys().map(String::as_str)
    }

    /// May a link point at `r`? `Ok(true)` means the end is unverified
    /// (`url:`, `gh:`).
    pub fn check(&self, r: &Ref) -> Result<bool, NotSupported> {
        match r {
            Ref::Item { prefix, .. } if self.items.contains_key(prefix) => Ok(false),
            Ref::Item { prefix, .. } => Err(NotSupported {
                namespace: prefix.clone(),
                message: format!(
                    "the {prefix} namespace is not registered (registered: {}); a link into it waits for its plugin",
                    self.items.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            }),
            Ref::Url(_) | Ref::Gh { .. } => Ok(true),
            Ref::Blob(_) if self.blob => Ok(false),
            Ref::Blob(_) => Err(NotSupported {
                namespace: "blob".into(),
                message:
                    "the blob namespace is not registered; attachments wait for the blob plugin"
                        .into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_print_round_trip() {
        for s in [
            "FT-7",
            "AS-1",
            "LK-12",
            "url:https://example.com/a?b=c",
            "gh:owner/repo#12",
            "blob:sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ] {
            let r = Ref::parse(s).unwrap();
            assert_eq!(r.to_string(), s);
            let j = serde_json::to_string(&r).unwrap();
            assert_eq!(serde_json::from_str::<Ref>(&j).unwrap(), r);
        }
    }

    #[test]
    fn bad_ends_are_refused() {
        for s in [
            "",
            "FT",
            "FT-0",
            "FT-01",
            "ft-3",
            "FTTT-3",
            "FT-x",
            "url:",
            "url:a b",
            "gh:x#1",
            "gh:a/b",
            "gh:a/b#0",
            "blob:md5:ab",
            "blob:sha256:XYZ",
            "banana",
        ] {
            assert!(Ref::parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn unregistered_namespace_is_not_supported_and_external_is_unverified() {
        let mut ns = Namespaces::new();
        ns.register("FT", "tickets").unwrap();
        assert_eq!(ns.check(&Ref::parse("FT-1").unwrap()), Ok(false));
        assert_eq!(ns.check(&Ref::parse("url:https://x.y").unwrap()), Ok(true));
        assert_eq!(ns.check(&Ref::parse("gh:a/b#3").unwrap()), Ok(true));
        let e = ns.check(&Ref::parse("LI-3").unwrap()).unwrap_err();
        assert_eq!(e.namespace, "LI");
        assert!(
            ns.check(&Ref::parse(&format!("blob:sha256:{}", "0".repeat(64)).to_owned()).unwrap())
                .is_err()
        );
        ns.register_blob();
        assert!(
            ns.check(&Ref::parse(&format!("blob:sha256:{}", "0".repeat(64))).unwrap())
                .is_ok()
        );
        assert!(ns.register("FT", "other").is_err());
        ns.register("LI", "lists").unwrap();
        assert!(ns.check(&Ref::parse("LI-3").unwrap()).is_ok());
    }
}
