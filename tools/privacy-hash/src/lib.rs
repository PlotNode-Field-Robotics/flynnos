//! The private-data check: hashing and matching, no plain text kept.
//!
//! The owner keeps a list of private entries (one per line) on his own
//! machine. `privacy-hash` turns it into one blob of salted hashes that goes
//! into a GitHub Actions secret. `privacy-scan` reads that blob, walks the
//! repository (every branch, every commit message, every file in history) and
//! the GitHub text (pull requests, issues, comments), and reports where a
//! match is, never what matched.
//!
//! # How text is compared
//!
//! Text and entries go through the same normalisation: split into words (runs
//! of letters and digits), lowercase each one. Punctuation and spacing do not
//! matter, so `(555) 123-4567` and `555.123.4567` give the same words.
//! Unicode normalisation (NFKC) is not applied: it needs a table that std does
//! not have, and this tool takes no dependencies beyond the repository's own
//! SHA-256. Lowercasing is std's Unicode lowercase.
//!
//! An entry of `k` words is hashed once, as the `k`-gram of its words. The scan
//! hashes every 1-gram up to `max_words`-gram of the text (the blob records the
//! longest entry) and looks each one up. A one-word entry therefore matches
//! that word anywhere; a three-word entry matches only those three words next
//! to each other, across a line break too.
//!
//! The hash is `SHA-256(salt || 0x00 || words joined by one space)`.
//!
//! # Blob format
//!
//! One line of ASCII: `PH1:<max_words>:<salt hex>:<hash hex>,<hash hex>,...`
//! (hashes sorted, so the same list and salt give the same blob). A GitHub
//! secret holds at most 48 KB, which is about 750 entries; `Blob::encode`
//! refuses more.

#![forbid(unsafe_code)]

pub mod repo;

use disc_sha256::sha256;
use std::collections::{BTreeMap, BTreeSet};

pub const BLOB_VERSION: &str = "PH1";
/// Longest entry, in words.
pub const MAX_WORDS: usize = 16;
/// What a GitHub Actions secret can hold.
pub const MAX_BLOB_BYTES: usize = 48 * 1024;

/// The words of `text`, lowercased, each with the 1-based line it starts on.
pub fn words(text: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut line = 1usize;
    let mut cur = String::new();
    let mut cur_line = 1usize;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if cur.is_empty() {
                cur_line = line;
            }
            cur.extend(c.to_lowercase());
        } else if !cur.is_empty() {
            out.push((std::mem::take(&mut cur), cur_line));
        }
        if c == '\n' {
            line += 1;
        }
    }
    if !cur.is_empty() {
        out.push((cur, cur_line));
    }
    out
}

/// `SHA-256(salt || 0x00 || words joined by a space)`.
pub fn hash_words<S: AsRef<str>>(salt: &[u8], ws: &[S]) -> [u8; 32] {
    let mut msg = salt.to_vec();
    msg.push(0);
    for (i, w) in ws.iter().enumerate() {
        if i > 0 {
            msg.push(b' ');
        }
        msg.extend_from_slice(w.as_ref().as_bytes());
    }
    sha256(&msg)
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok())
        .collect()
}

/// A problem with one input line. Only the line number is ever reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    /// The line has no letters or digits, so there is nothing to hash.
    Empty { line: usize },
    /// The line has more than [`MAX_WORDS`] words and was left out.
    TooLong { line: usize },
    /// A single word shorter than 4 characters will match all over the place.
    ShortWord { line: usize },
}

/// A match: the 1-based line it starts on, and how many entries matched there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    pub count: usize,
}

/// The salted hashes of a list, and what the scan needs to use them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    salt: Vec<u8>,
    max_words: usize,
    hashes: BTreeSet<[u8; 32]>,
}

impl Blob {
    /// Hash `list` (one entry per line; blank lines are skipped without a
    /// warning). Returns the blob and the warnings, by line number.
    pub fn build(salt: &[u8], list: &str) -> (Blob, Vec<Warning>) {
        let mut hashes = BTreeSet::new();
        let mut warnings = Vec::new();
        let mut max_words = 1;
        for (i, raw) in list.lines().enumerate() {
            let line = i + 1;
            if raw.trim().is_empty() {
                continue;
            }
            let ws: Vec<String> = words(raw).into_iter().map(|(w, _)| w).collect();
            if ws.is_empty() {
                warnings.push(Warning::Empty { line });
                continue;
            }
            if ws.len() > MAX_WORDS {
                warnings.push(Warning::TooLong { line });
                continue;
            }
            if ws.len() == 1 && ws[0].chars().count() < 4 {
                warnings.push(Warning::ShortWord { line });
            }
            max_words = max_words.max(ws.len());
            hashes.insert(hash_words(salt, &ws));
        }
        let blob = Blob {
            salt: salt.to_vec(),
            max_words,
            hashes,
        };
        (blob, warnings)
    }

    pub fn len(&self) -> usize {
        self.hashes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    /// The secret's value. Fails when it would not fit in a GitHub secret.
    pub fn encode(&self) -> Result<String, String> {
        let hs: Vec<String> = self.hashes.iter().map(|h| to_hex(h)).collect();
        let s = format!(
            "{BLOB_VERSION}:{}:{}:{}",
            self.max_words,
            to_hex(&self.salt),
            hs.join(",")
        );
        if s.len() > MAX_BLOB_BYTES {
            return Err(format!(
                "{} entries make a {} byte blob; a GitHub secret holds at most 48 KB ({MAX_BLOB_BYTES} bytes). Split the list across two secrets or shorten it.",
                self.hashes.len(),
                s.len()
            ));
        }
        Ok(s)
    }

    /// Read a blob back. The error never contains blob text.
    pub fn parse(s: &str) -> Result<Blob, String> {
        let bad = |why: &str| format!("not a privacy blob: {why}");
        let mut parts = s.trim().splitn(4, ':');
        if parts.next() != Some(BLOB_VERSION) {
            return Err(bad("wrong version marker"));
        }
        let max_words: usize = parts
            .next()
            .and_then(|p| p.parse().ok())
            .filter(|n| (1..=MAX_WORDS).contains(n))
            .ok_or_else(|| bad("bad word count"))?;
        let salt = parts
            .next()
            .and_then(from_hex)
            .filter(|s| s.len() >= 8)
            .ok_or_else(|| bad("bad salt"))?;
        let rest = parts.next().ok_or_else(|| bad("no hashes"))?;
        let mut hashes = BTreeSet::new();
        for h in rest.split(',').filter(|h| !h.is_empty()) {
            let b = from_hex(h)
                .filter(|b| b.len() == 32)
                .ok_or_else(|| bad("bad hash"))?;
            let mut a = [0u8; 32];
            a.copy_from_slice(&b);
            hashes.insert(a);
        }
        Ok(Blob {
            salt,
            max_words,
            hashes,
        })
    }

    /// Every place in `text` where an entry starts, one [`Hit`] per line.
    pub fn scan(&self, text: &str) -> Vec<Hit> {
        if self.hashes.is_empty() {
            return Vec::new();
        }
        let ws = words(text);
        let mut by_line: BTreeMap<usize, usize> = BTreeMap::new();
        for i in 0..ws.len() {
            let upto = self.max_words.min(ws.len() - i);
            let mut msg = self.salt.clone();
            msg.push(0);
            for n in 1..=upto {
                if n > 1 {
                    msg.push(b' ');
                }
                msg.extend_from_slice(ws[i + n - 1].0.as_bytes());
                if self.hashes.contains(&sha256(&msg)) {
                    *by_line.entry(ws[i].1).or_default() += 1;
                }
            }
        }
        by_line
            .into_iter()
            .map(|(line, count)| Hit { line, count })
            .collect()
    }
}

#[cfg(test)]
mod tests;
