//! What the search never shows or finds: the ids of people records and of
//! Flynn's marks (RL-53), and files that are also attached to one of them.

use super::index::private_kind;
use flynnos_items::model::{View, id_of_ref};
use flynnos_records::kinds::{MARK_PREFIX, PERSON_PREFIX};
use std::borrow::Cow;

/// The id prefixes of the hidden kinds. Which kinds those are is
/// [`private_kind`]'s to say; a test holds the two together.
const PREFIXES: [&str; 2] = [PERSON_PREFIX, MARK_PREFIX];

/// Is `word` the prefix of a hidden kind's ids (`pe` of `pe-7`)?
pub(super) fn is_prefix(word: &str) -> bool {
    PREFIXES.iter().any(|p| p.eq_ignore_ascii_case(word))
}

/// The length of a hidden id (`PE-7`) at the start of `rest`.
fn token_len(rest: &[u8]) -> Option<usize> {
    PREFIXES.iter().find_map(|p| {
        let n = p.len();
        let is = rest.len() > n + 1
            && rest[..n].eq_ignore_ascii_case(p.as_bytes())
            && rest[n] == b'-'
            && rest[n + 1].is_ascii_digit();
        is.then(|| {
            n + 1
                + rest[n + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count()
        })
    })
}

/// `text` with each hidden id replaced by `with`; the item page's rule.
pub(super) fn replace<'a>(text: &'a str, with: &str) -> Cow<'a, str> {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let (mut i, mut last) = (0, 0);
    while i < bytes.len() {
        let starts = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        match starts.then(|| token_len(&bytes[i..])).flatten() {
            Some(len) => {
                out.push_str(&text[last..i]);
                out.push_str(with);
                i += len;
                last = i;
            }
            None => i += 1,
        }
    }
    if last == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[last..]);
    Cow::Owned(out)
}

/// `text` as it may be shown: a hidden id reads `[hidden]`.
pub(super) fn mask(text: &str) -> Cow<'_, str> {
    replace(text, "[hidden]")
}

/// `text` as it may be found: a hidden id is not there at all.
pub(super) fn strip(text: &str) -> Cow<'_, str> {
    replace(text, " ")
}

/// Is the file `hash` also attached to a hidden record (voided or not)? Then
/// no page lists it and nothing about it is searched, wherever else it is.
pub(super) fn blob(v: &View, hash: &str) -> bool {
    v.blob_attachments(hash).iter().any(|r| {
        r.live()
            && id_of_ref(&r.from)
                .and_then(|id| v.items.get(&id))
                .is_some_and(|i| private_kind(&i.kind))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prefixes_are_those_of_the_private_kinds() {
        let zone = flynnos_platform::HomeZone::default();
        let plugins = crate::default_plugins(&zone).expect("the plugins load");
        let tron = flynnos_tron::Tron::boot(
            disc_store_file::MemStore::new(),
            plugins,
            flynnos_tron::TronConfig::default(),
            std::sync::Arc::new(flynnos_items::store::ManualClock::new(1_796_472_000_000)),
            std::sync::Arc::new(flynnos_items::store::CounterRng::default()),
        )
        .unwrap();
        let reader = tron.reader();
        let mut want: Vec<&str> = reader
            .schema()
            .kinds()
            .iter()
            .filter(|k| private_kind(&k.name))
            .map(|k| k.prefix.as_str())
            .collect();
        want.sort_unstable();
        let mut have = PREFIXES.to_vec();
        have.sort_unstable();
        assert_eq!(have, want);
    }
}
