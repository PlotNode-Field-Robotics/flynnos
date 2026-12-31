//! The scrubber's searching patterns, and a small way to run the big ones
//! (FT-1913).
//!
//! A bounded repeat of a Unicode class (`[^\s"]{1,1024}`) costs megabytes:
//! every copy holds the states that step through UTF-8. The same pattern over
//! bytes is several times smaller. It matches the same when the text is shown
//! to it with **one byte for every character** ([`stand_in`]): ASCII stays,
//! and any other character becomes a byte that the pattern treats as it
//! treats that character. Offsets are mapped back, so the rules see the real
//! text. Nothing is compiled twice.
//!
//! A pattern may run this way only if it cannot tell two characters with the
//! same stand-in apart: it is pure ASCII, its only Unicode class is `\s`, and
//! `(?i)`, if any, covers all of it. With `\b` it must also take `_` wherever
//! it takes another character that is not ASCII, and nowhere else (see
//! [`Pat::narrow`]).

use regex::Regex;

/// Most groups of any scanned pattern, the whole match included.
const GROUPS: usize = 6;

/// Stands for a character that is no white space (and, under `\b`, no word).
const OTHER: u8 = 0x80;
/// Stands for white space that is not ASCII.
const SPACE: u8 = 0x81;

enum Engine {
    /// Run as written.
    Text(Regex),
    /// Run over stand-in bytes.
    Narrow {
        re: regex::bytes::Regex,
        /// The pattern ignores case.
        fold: bool,
        /// Stands for a word character that is not ASCII.
        word: u8,
        #[cfg(test)]
        as_written: Regex,
    },
}

/// A compiled pattern.
pub(super) struct Pat(Engine);

#[cfg(test)]
thread_local! {
    /// Search with the patterns as written, to compare.
    pub(super) static AS_WRITTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Characters made into stand-in bytes on this thread.
    pub(super) static MAPPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Pat {
    /// A pattern run as written.
    pub(super) fn text(re: Regex) -> Pat {
        assert!(re.captures_len() <= GROUPS);
        Pat(Engine::Text(re))
    }

    /// A pattern run over stand-in bytes. A pattern with `\b` must not name
    /// `_` in any class that lists what it takes, and must take `_` in every
    /// class that lists what it refuses: the tests compare it with the pattern
    /// as written.
    pub(super) fn narrow(source: &str) -> Pat {
        let plain = source.replace(r"\\", "");
        assert!(
            source.is_ascii()
                && ![r"\w", r"\W", r"\d", r"\D", r"\S", r"\B", r"\p", r"\P"]
                    .iter()
                    .any(|c| plain.contains(c))
                && !plain.contains("(?i:"),
            "pattern cannot run over bytes"
        );
        let re = regex::bytes::Regex::new(&format!("(?-u){}", byte_spaces(source)))
            .expect("scrubber pattern compiles");
        assert!(re.captures_len() <= GROUPS);
        Pat(Engine::Narrow {
            re,
            fold: source.starts_with("(?i)"),
            word: if plain.contains(r"\b") { b'_' } else { OTHER },
            #[cfg(test)]
            as_written: Regex::new(source).expect("scrubber pattern compiles"),
        })
    }

    /// The pattern over one text, for any number of searches in it.
    pub(super) fn on<'p, 's>(&'p self, text: &'s str) -> Hay<'p, 's> {
        let mapped = match &self.0 {
            Engine::Narrow { fold, word, .. } if !text.is_ascii() => {
                Some(Mapped::new(text, *fold, *word))
            }
            _ => None,
        };
        Hay {
            pat: self,
            text,
            mapped,
        }
    }

    pub(super) fn captures<'s>(&self, text: &'s str) -> Option<Caps<'s>> {
        self.on(text).captures_at(0)
    }

    pub(super) fn find<'s>(&self, text: &'s str) -> Option<Span<'s>> {
        self.captures(text)?.get(0)
    }

    /// Every match, left to right, of a pattern that takes no empty text.
    pub(super) fn find_iter<'p, 's>(
        &'p self,
        text: &'s str,
    ) -> impl Iterator<Item = Span<'s>> + use<'p, 's> {
        let hay = self.on(text);
        let mut pos = 0;
        std::iter::from_fn(move || {
            let found = hay.captures_at(pos)?.get(0)?;
            pos = found.end();
            Some(found)
        })
    }

    pub(super) fn is_match(&self, text: &str) -> bool {
        self.captures(text).is_some()
    }
}

/// `\s` written as the bytes that stand for white space.
fn byte_spaces(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut classes = 0u32;
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('s') if classes > 0 => out.push_str(r"\t-\r \x81"),
                Some('s') => out.push_str(r"[\t-\r \x81]"),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            },
            '[' => {
                classes += 1;
                out.push(c);
            }
            ']' => {
                classes = classes.saturating_sub(1);
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The byte that stands for `c`.
pub(super) fn stand_in(c: char, fold: bool, word: u8) -> u8 {
    match c {
        _ if c.is_ascii() => c as u8,
        // The two characters outside ASCII that `(?i)` takes for a letter.
        '\u{17f}' if fold => b's',
        '\u{212a}' if fold => b'k',
        _ if c.is_whitespace() => SPACE,
        _ if word != OTHER && is_word(c) => word,
        _ => OTHER,
    }
}

/// `\w`, as the regex crate has it.
fn is_word(c: char) -> bool {
    static WORD: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    WORD.get_or_init(|| Regex::new(r"\A\w").expect("word pattern compiles"))
        .is_match(c.encode_utf8(&mut [0; 4]))
}

struct Mapped {
    bytes: Vec<u8>,
    /// Where each character starts in the text, and the end of the text.
    starts: Vec<usize>,
}

impl Mapped {
    fn new(text: &str, fold: bool, word: u8) -> Mapped {
        let mut bytes = Vec::with_capacity(text.len());
        let mut starts = Vec::with_capacity(text.len() + 1);
        for (at, c) in text.char_indices() {
            starts.push(at);
            bytes.push(stand_in(c, fold, word));
        }
        starts.push(text.len());
        #[cfg(test)]
        MAPPED.set(MAPPED.get() + bytes.len());
        Mapped { bytes, starts }
    }
}

/// A pattern over one text.
pub(super) struct Hay<'p, 's> {
    pat: &'p Pat,
    text: &'s str,
    mapped: Option<Mapped>,
}

impl<'s> Hay<'_, 's> {
    /// The first match that starts at or after `pos`.
    pub(super) fn captures_at(&self, pos: usize) -> Option<Caps<'s>> {
        let mut spans = [None; GROUPS];
        match &self.pat.0 {
            Engine::Text(re) => fill(&mut spans, &re.captures_at(self.text, pos)?),
            #[cfg(test)]
            Engine::Narrow { as_written, .. } if AS_WRITTEN.get() => {
                fill(&mut spans, &as_written.captures_at(self.text, pos)?)
            }
            Engine::Narrow { re, .. } => {
                let (hay, from) = match &self.mapped {
                    Some(m) => (&m.bytes[..], m.starts.partition_point(|&at| at < pos)),
                    None => (self.text.as_bytes(), pos),
                };
                let found = re.captures_at(hay, from)?;
                let back = |at: usize| self.mapped.as_ref().map_or(at, |m| m.starts[at]);
                for (i, span) in spans.iter_mut().enumerate().take(found.len()) {
                    *span = found.get(i).map(|g| (back(g.start()), back(g.end())));
                }
            }
        }
        Some(Caps {
            text: self.text,
            spans,
        })
    }
}

fn fill(spans: &mut [Option<(usize, usize)>; GROUPS], found: &regex::Captures) {
    for (i, span) in spans.iter_mut().enumerate().take(found.len()) {
        *span = found.get(i).map(|g| (g.start(), g.end()));
    }
}

/// The groups of one match.
pub(super) struct Caps<'s> {
    text: &'s str,
    spans: [Option<(usize, usize)>; GROUPS],
}

impl<'s> Caps<'s> {
    pub(super) fn get(&self, i: usize) -> Option<Span<'s>> {
        let (start, end) = (*self.spans.get(i)?)?;
        Some(Span {
            text: self.text,
            start,
            end,
        })
    }
}

impl std::ops::Index<usize> for Caps<'_> {
    type Output = str;

    /// The text of group `i`, which must have matched.
    fn index(&self, i: usize) -> &str {
        self.get(i).expect("the group matched").as_str()
    }
}

/// One group of a match.
#[derive(Clone, Copy)]
pub(super) struct Span<'s> {
    text: &'s str,
    start: usize,
    end: usize,
}

impl<'s> Span<'s> {
    pub(super) fn start(&self) -> usize {
        self.start
    }

    pub(super) fn end(&self) -> usize {
        self.end
    }

    pub(super) fn as_str(&self) -> &'s str {
        &self.text[self.start..self.end]
    }

    pub(super) fn len(&self) -> usize {
        self.end - self.start
    }
}

#[cfg(test)]
mod tests;
