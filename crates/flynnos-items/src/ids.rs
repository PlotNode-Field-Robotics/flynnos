//! Item ids: one dense counter per prefix, never reused.
//!
//! An item's internal id is a `u64` (the ledger stream). It is a pure function
//! of the display id: `FT-21` is prefix `FT`, number 21. The prefix (one to
//! three capital letters) is packed into the bits above [`NUM_BITS`], the
//! number into the bits below. Because the mapping is a function, parsing and
//! formatting need no side table, an id is the same on every replay, and two
//! prefixes can never collide.
//!
//! `FT` (tickets) is code 0: ledgers written before per-prefix numbering used
//! one bare counter for every item (shown as `E-n` and `T-n`), so those
//! streams are exactly the `FT-n` items. This is the migration for old data;
//! see also [`crate::model::upcast_created_v1`] and `Schema::legacy_prefix`.
//!
//! Numbers are handed out by the store at commit: the next number of a prefix
//! is one more than the highest it has ever held, and the read model never
//! forgets a number, not even a voided one, so a number is never reused.

/// Bits of an internal id that hold the number.
pub const NUM_BITS: u32 = 40;
/// The largest number a prefix can reach.
pub const MAX_NUM: u64 = (1 << NUM_BITS) - 1;
/// The prefix whose items keep their bare stream number as id.
pub const LEGACY_PREFIX: &str = "FT";

/// Is `p` a usable id prefix: one to three capital ASCII letters?
pub fn valid_prefix(p: &str) -> bool {
    (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_uppercase())
}

/// The code of a prefix: base 27 over `A..Z` = 1..26, except `FT` = 0.
pub fn prefix_code(p: &str) -> Option<u64> {
    if !valid_prefix(p) {
        return None;
    }
    if p == LEGACY_PREFIX {
        return Some(0);
    }
    Some(
        p.bytes()
            .fold(0u64, |a, b| a * 27 + u64::from(b - b'A' + 1)),
    )
}

/// The prefix of a code (the inverse of [`prefix_code`]), if there is one.
pub fn code_prefix(code: u64) -> Option<String> {
    if code == 0 {
        return Some(LEGACY_PREFIX.into());
    }
    let mut c = code;
    let mut out = Vec::new();
    while c > 0 {
        let d = c % 27;
        if d == 0 {
            return None;
        }
        out.push(b'A' + (d - 1) as u8);
        c /= 27;
    }
    out.reverse();
    let s = String::from_utf8(out).ok()?;
    // `FT` has exactly one code, 0; its base-27 form is not an id
    if valid_prefix(&s) && s != LEGACY_PREFIX {
        Some(s)
    } else {
        None
    }
}

/// The internal id of `prefix`-`num`.
pub fn make_id(prefix: &str, num: u64) -> Option<u64> {
    if num == 0 || num > MAX_NUM {
        return None;
    }
    Some((prefix_code(prefix)? << NUM_BITS) | num)
}

/// The code (the high part) of an internal id.
pub fn code_of(id: u64) -> u64 {
    id >> NUM_BITS
}

/// The number (the low part) of an internal id.
pub fn num_of(id: u64) -> u64 {
    id & MAX_NUM
}

/// `(prefix, number)` of an internal id, or `None` for a stream that is not
/// an item (a claim, comment or journal stream, or a corrupt id).
pub fn split_id(id: u64) -> Option<(String, u64)> {
    let n = num_of(id);
    if n == 0 {
        return None;
    }
    code_prefix(code_of(id)).map(|p| (p, n))
}

/// Prefixes whose numbers show padded to a fixed width, so a decision keeps
/// the number every doc and commit already cites (`F-058`). Only these two;
/// every other id shows its bare number.
pub const PADDED: &[(&str, usize)] = &[("F", 3), ("D", 3)];

/// The display width of `prefix`' numbers (0 = unpadded).
pub fn pad_width(prefix: &str) -> usize {
    PADDED
        .iter()
        .find(|(p, _)| *p == prefix)
        .map_or(0, |(_, w)| *w)
}

/// The display form, `FT-21`; `F-058` and `D-084` for the padded prefixes.
pub fn display(id: u64) -> String {
    match split_id(id) {
        Some((p, n)) => format!("{p}-{n:0w$}", w = pad_width(&p)),
        None => format!("?-{id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_legacy_code() {
        for p in [
            "FT", "AS", "PL", "RS", "PJ", "VW", "LK", "RD", "A", "ZZZ", "E", "T",
        ] {
            let id = make_id(p, 12).unwrap();
            assert_eq!(split_id(id), Some((p.to_owned(), 12)), "{p}");
            assert_eq!(display(id), format!("{p}-12"));
        }
        // old bare stream numbers are FT items
        assert_eq!(make_id("FT", 7), Some(7));
        assert_eq!(display(7), "FT-7");
    }

    #[test]
    fn prefixes_never_collide() {
        let mut seen = std::collections::BTreeSet::new();
        let letters: Vec<char> = ('A'..='Z').collect();
        for a in &letters {
            let mut ps = vec![a.to_string()];
            for b in &letters {
                ps.push(format!("{a}{b}"));
                for c in ['A', 'M', 'Z'] {
                    ps.push(format!("{a}{b}{c}"));
                }
            }
            for p in ps {
                assert!(seen.insert(prefix_code(&p).unwrap()), "collision on {p}");
            }
        }
    }

    #[test]
    fn decisions_display_padded_and_nothing_else_does() {
        assert_eq!(display(make_id("F", 58).unwrap()), "F-058");
        assert_eq!(display(make_id("F", 1234).unwrap()), "F-1234");
        assert_eq!(display(make_id("D", 7).unwrap()), "D-007");
        assert_eq!(display(make_id("FT", 12).unwrap()), "FT-12");
        assert_eq!(display(make_id("RL", 5).unwrap()), "RL-5");
        assert_eq!(pad_width("AS"), 0);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(prefix_code("").is_none());
        assert!(prefix_code("ab").is_none());
        assert!(prefix_code("ABCD").is_none());
        assert!(prefix_code("A1").is_none());
        assert!(make_id("AS", 0).is_none());
        assert!(make_id("AS", MAX_NUM + 1).is_none());
        assert!(split_id(1 << 61).is_none());
        // the only code for FT is 0
        assert!(code_prefix(prefix_code_raw("FT")).is_none());
    }

    fn prefix_code_raw(p: &str) -> u64 {
        p.bytes()
            .fold(0u64, |a, b| a * 27 + u64::from(b - b'A' + 1))
    }
}

/// `text` with every person id (`PE-7`, any case, any digits) taken out and
/// the spaces closed up. A person id is dropped wherever it sits, inside
/// punctuation (`(PE-7)`, `PE-7/PE-8`) or glued to a word (`xPE-7`): the
/// strictest privacy class never appears in a row an agent reads.
pub fn scrub_person_ids(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let hit = b[i..].len() > 3
            && b[i].eq_ignore_ascii_case(&b'P')
            && b[i + 1].eq_ignore_ascii_case(&b'E')
            && b[i + 2] == b'-'
            && b[i + 3].is_ascii_digit();
        if hit {
            i += 3;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            out.push(' ');
        } else {
            // copy one whole character
            let n = text[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[i..i + n]);
            i += n;
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod scrub_tests {
    use super::scrub_person_ids;

    #[test]
    fn person_ids_go_wherever_they_sit() {
        assert_eq!(scrub_person_ids("ask PE-12 first"), "ask first");
        assert_eq!(
            scrub_person_ids("(PE-7) and PE-7/PE-8 and xPE-7y"),
            "( ) and / and x y"
        );
        assert_eq!(scrub_person_ids("pe-9, then pe-10."), ", then .");
        assert_eq!(
            scrub_person_ids("PE- and PE-x and PET-1"),
            "PE- and PE-x and PET-1"
        );
        assert_eq!(
            scrub_person_ids("caf\u{e9} PE-3 \u{1f600}"),
            "caf\u{e9} \u{1f600}"
        );
    }
}
