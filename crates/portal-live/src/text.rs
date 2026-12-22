//! Text that comes from outside the process (the server, ssh's stderr).
//!
//! Everything a lens draws from the link goes through [`clean`] first: a
//! compromised or buggy server must not be able to move the cursor, repaint
//! the screen, or make one line look like another with bidi overrides.
//! [`read_line_capped`] bounds how much a peer can make PORTAL hold in memory.

use std::io::{BufRead, Read};

/// `s` without control characters (C0, DEL, C1, which includes ESC), without
/// bidirectional controls and isolates, and without zero-width characters.
/// Tab and newline become a space so the text stays on one line.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\t' | '\n' | '\r' => Some(' '),
            c => visible(c),
        })
        .collect()
}

/// [`clean`] for a text of many lines (a Markdown body, notes): line breaks
/// and tabs stay, so what is read can be saved back. CRLF and a lone CR
/// become a newline.
pub fn clean_multiline(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .filter_map(|c| match c {
            '\t' | '\n' => Some(c),
            '\r' => Some('\n'),
            c => visible(c),
        })
        .collect()
}

/// `c`, unless it could move the cursor, reorder a line or hide in it.
fn visible(c: char) -> Option<char> {
    match c {
        c if c.is_control() => None,
        // LRM, RLM, ALM, the embedding/override block, and the isolates
        '\u{200E}' | '\u{200F}' | '\u{061C}' => None,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => None,
        // zero-width space, joiners, word joiner, BOM
        '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' => None,
        c => Some(c),
    }
}

/// What [`read_line_capped`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// A line (without its newline), as UTF-8 (lossy).
    Text(String),
    /// More than `cap` bytes without a newline.
    TooLong,
    Eof,
}

/// Reads one line, holding at most `cap` bytes of it.
pub fn read_line_capped<R: BufRead>(r: &mut R, cap: usize) -> std::io::Result<Line> {
    let mut buf = Vec::new();
    let n = r
        .by_ref()
        .take(cap as u64 + 1)
        .read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(Line::Eof);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > cap {
        return Ok(Line::TooLong);
    }
    Ok(Line::Text(String::from_utf8_lossy(&buf).into_owned()))
}

/// Today's date (`YYYY-MM-DD`) in the home zone from the Mac's own clock; the
/// fallback when the ledger has not said what today is.
pub fn local_date_today() -> String {
    let name = std::env::var("FLYNNOS_TIME_ZONE").unwrap_or_else(|_| "America/Phoenix".into());
    let tz = jiff::tz::TimeZone::get(&name).unwrap_or(jiff::tz::TimeZone::UTC);
    jiff::Timestamp::now()
        .to_zoned_datetime(tz)
        .strftime("%Y-%m-%d")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_drops_terminal_and_bidi_tricks() {
        assert_eq!(clean("plain · ✓ ünï"), "plain · ✓ ünï");
        assert_eq!(clean("a\x1b[2Jb\x07c\u{9b}d\x7fe"), "a[2Jbcde");
        assert_eq!(clean("a\u{202E}gnp.exe\u{202C}"), "agnp.exe");
        assert_eq!(clean("x\u{2066}y\u{2069}\u{200B}z\u{FEFF}"), "xyz");
        assert_eq!(clean("two\nlines\tand\rmore"), "two lines and more");
    }

    #[test]
    fn clean_multiline_keeps_the_lines_and_drops_the_tricks() {
        let md = "# Pump\n\n\tPrime it.\n- a\n\n";
        assert_eq!(clean_multiline(md), md);
        assert_eq!(clean_multiline("a\r\n\r\nb\rc\r\n"), "a\n\nb\nc\n");
        assert_eq!(
            clean_multiline("a\u{202E}b\x1b[2J\u{200B}\n\u{2066}c\x00"),
            "ab[2J\nc"
        );
    }

    #[test]
    fn lines_are_capped_and_eof_is_seen() {
        let mut r = std::io::Cursor::new(b"ab\ncd".to_vec());
        assert_eq!(
            read_line_capped(&mut r, 8).unwrap(),
            Line::Text("ab".into())
        );
        assert_eq!(
            read_line_capped(&mut r, 8).unwrap(),
            Line::Text("cd".into())
        );
        assert_eq!(read_line_capped(&mut r, 8).unwrap(), Line::Eof);
        let mut r = std::io::Cursor::new(vec![b'x'; 100]);
        assert_eq!(read_line_capped(&mut r, 8).unwrap(), Line::TooLong);
        // exactly at the cap is fine
        let mut r = std::io::Cursor::new(b"12345678\nrest\n".to_vec());
        assert_eq!(
            read_line_capped(&mut r, 8).unwrap(),
            Line::Text("12345678".into())
        );
    }
}
