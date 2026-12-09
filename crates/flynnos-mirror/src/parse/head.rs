//! Heading parsers and printers for the two decision series.

use crate::model::{AddKind, Stamp};
use crate::text::{leading_number, paren_group, starts_with_date};

/// A parsed `## F-n ...` heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FHead {
    pub n: u32,
    pub kind: Option<AddKind>,
    pub stamp: Option<Stamp>,
    pub title: String,
}

/// Parse an F heading (the text after `## `): `F-58 (when): title`,
/// `F-052 addendum (when): title`, `F-053 clarification (when)`.
/// `None` when it does not fit one of those forms.
pub fn parse_f_heading(text: &str) -> Option<FHead> {
    let s = text.strip_prefix("F-")?;
    let (n, rest) = leading_number(s)?;
    let mut rest = rest.trim_start();
    let mut kind = None;
    for (word, k) in [
        ("addendum", AddKind::Addendum),
        ("clarification", AddKind::Clarification),
    ] {
        if let Some(r) = rest.strip_prefix(word)
            && (r.is_empty() || r.starts_with([' ', '(', ':']))
        {
            kind = Some(k);
            rest = r.trim_start();
            break;
        }
    }
    let mut stamp = None;
    if rest.starts_with('(') {
        let (inner, end) = paren_group(rest)?;
        stamp = Some(Stamp::parse(inner, false));
        rest = rest[end..].trim_start();
    }
    let title = if rest.is_empty() {
        String::new()
    } else {
        rest.strip_prefix(':')?.trim().to_string()
    };
    Some(FHead {
        n,
        kind,
        stamp,
        title,
    })
}

/// Print the canonical F heading line (without `## ` and newline).
pub fn print_f_heading(
    n: u32,
    kind: Option<AddKind>,
    stamp: Option<&Stamp>,
    title: &str,
) -> String {
    let mut s = format!("F-{n:03}");
    if let Some(k) = kind {
        s.push(' ');
        s.push_str(k.word());
    }
    if let Some(st) = stamp {
        s.push_str(" (");
        s.push_str(&st.inner());
        s.push(')');
    }
    if !title.is_empty() {
        s.push_str(": ");
        s.push_str(title);
    }
    s
}

/// A parsed `## D-n ...` heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DHead {
    pub n: u32,
    /// Last id of a `D-a .. D-b` group heading.
    pub last: Option<u32>,
    pub status_update: bool,
    pub stamp: Option<Stamp>,
    pub title: String,
}

/// Parse a D heading (the text after `## `). Handles every form seen:
/// `D-1 — t (date, who)`, `D-7: t (date, who)`, `D-9 (date): t`,
/// `D-120 .. D-135: t (date, who)` and `D-84 status update (date): t`.
pub fn parse_d_heading(text: &str) -> Option<DHead> {
    let s = text.strip_prefix("D-")?;
    let (n, rest) = leading_number(s)?;
    let mut rest = rest.trim_start();
    let mut last = None;
    for sep in ["..", "–", "-"] {
        if let Some(r) = rest.strip_prefix(sep) {
            let r = r.trim_start();
            if let Some(r2) = r.strip_prefix("D-")
                && let Some((m, r3)) = leading_number(r2)
            {
                last = Some(m);
                rest = r3.trim_start();
                break;
            }
        }
    }
    let mut status_update = false;
    if let Some(r) = rest.strip_prefix("status update") {
        status_update = true;
        rest = r.trim_start();
    }
    if rest.starts_with('(') {
        let (inner, end) = paren_group(rest)?;
        let stamp = Some(Stamp::parse(inner, true));
        let after = rest[end..].trim_start();
        let title = after.strip_prefix(':').unwrap_or(after).trim().to_string();
        return Some(DHead {
            n,
            last,
            status_update,
            stamp,
            title,
        });
    }
    let region = rest
        .strip_prefix('—')
        .or_else(|| rest.strip_prefix('–'))
        .or_else(|| rest.strip_prefix(':'))
        .unwrap_or(rest)
        .trim();
    // The date group is the last parenthesis group whose text starts with a date.
    let mut found = None;
    let mut from = 0;
    while let Some(i) = region[from..].find('(') {
        let at = from + i;
        if starts_with_date(&region[at + 1..]) {
            found = Some(at);
        }
        from = at + 1;
    }
    let (title, stamp) = match found {
        Some(at) => {
            let (inner, _) = paren_group(&region[at..])?;
            (
                region[..at].trim_end().to_string(),
                Some(Stamp::parse(inner, true)),
            )
        }
        None => (region.to_string(), None),
    };
    Some(DHead {
        n,
        last,
        status_update,
        stamp,
        title,
    })
}
