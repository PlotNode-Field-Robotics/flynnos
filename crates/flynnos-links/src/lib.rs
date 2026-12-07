//! FlynnOS typed link graph (WP-2).
//!
//! A link is stored **once**, as its own record `LK-n`; the wording in both
//! directions comes from the link type, and the backlink side is a derived
//! index that is never written. This crate holds everything about links that
//! does not need the item store:
//!
//! - [`refs`]: what a link end is (`FT-7`, `url:`, `gh:`, `blob:`) and which
//!   namespaces are registered ([`refs::Namespaces`]);
//! - [`rules`]: the table of link types with wording, ends, cardinality and
//!   the acyclic flag ([`rules::LinkTable`]);
//! - [`index`]: the link records and the derived backlink index
//!   ([`index::LinkIndex`]), a pure fold target for a TRAIL projection;
//! - [`check`]: the checks, written as **pure functions** over a link view
//!   and a batch of effects, so the rules layer (K-2) can register them as
//!   rules without changing them. Nothing here writes.
//!
//! The store (`flynnos-items`) depends on this crate, not the other way: it
//! folds link events into a [`index::LinkIndex`] and calls the checks from
//! its planner and its commit path.
#![forbid(unsafe_code)]

pub mod check;
pub mod index;
pub mod refs;
pub mod rules;

pub use check::{Change, LinkProblem};
pub use index::{Dangling, LinkIndex, LinkRecord, Removal};
pub use refs::{Existence, Namespaces, Ref, Resolve};
pub use rules::{End, LinkRule, LinkTable, SetBy};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The id prefix of link records: `LK-n`.
pub const LINK_PREFIX: &str = "LK";

/// The body of a link event in the ledger. `from` is absent on a record
/// upcast from the old layout, where the link sat on its source item's
/// stream and the stream said where it came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkBody {
    pub ty: String,
    /// canonical form of the far end (`FT-3`, `url:https://...`)
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

/// What a link carries beyond its ends and type (the optional parts of a
/// `link` op). `to_ext` replaces the item end when the far end is not an item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkExtra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

impl LinkExtra {
    pub fn is_empty(&self) -> bool {
        *self == LinkExtra::default()
    }
}

pub const MAX_NOTE: usize = 500;
pub const MAX_FILENAME: usize = 255;
/// Longest attachment caption, in characters.
pub const MAX_CAPTION: usize = 500;

/// Text shown to people (a file name, a caption): no control characters
/// (so no terminal escapes or newlines), no bidi overrides or isolates, no
/// zero-width or other invisible format characters.
pub fn display_text_ok(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || is_format(c))
}

/// An attachment's display name: one name (no `/` or `\\`, not `.` or
/// `..`), 1 to [`MAX_FILENAME`] characters, [`display_text_ok`].
pub fn filename_ok(f: &str) -> Result<(), String> {
    if f.trim().is_empty() || f == "." || f == ".." {
        return Err("a filename is not empty, . or ..".into());
    }
    if f.contains(['/', '\\']) {
        return Err("a filename is one name, with no / or \\".into());
    }
    if f.chars().count() > MAX_FILENAME {
        return Err(format!("a filename is at most {MAX_FILENAME} characters"));
    }
    if !display_text_ok(f) {
        return Err("a filename has no control, bidi or invisible characters".into());
    }
    Ok(())
}

/// Unicode format characters (category Cf) and the soft hyphen.
fn is_format(c: char) -> bool {
    matches!(c as u32,
        0x00AD
        | 0x0600..=0x0605
        | 0x061C
        | 0x06DD
        | 0x070F
        | 0x0890..=0x0891
        | 0x08E2
        | 0x180E
        | 0x200B..=0x200F
        | 0x202A..=0x202E
        | 0x2060..=0x2064
        | 0x2066..=0x206F
        | 0xFEFF
        | 0xFFF9..=0xFFFB
        | 0x110BD
        | 0x110CD
        | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A
        | 0xE0001
        | 0xE0020..=0xE007F)
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn filenames_and_captions_refuse_hidden_characters() {
        assert!(filename_ok("wiring.jpg").is_ok());
        assert!(filename_ok("Schaltplan ü.pdf").is_ok());
        for bad in [
            "",
            " ",
            ".",
            "..",
            "a/b",
            "a\\b",
            "a\u{1b}[31m",
            "evil\u{202e}gpj.exe",
            "a\u{200b}b",
            "a\nb",
        ] {
            assert!(filename_ok(bad).is_err(), "{bad:?}");
        }
        assert!(filename_ok(&"x".repeat(256)).is_err());
        assert!(display_text_ok("the panel, left side"));
        assert!(!display_text_ok("x\u{2066}y"));
        assert!(!display_text_ok("bell\u{7}"));
    }
}
