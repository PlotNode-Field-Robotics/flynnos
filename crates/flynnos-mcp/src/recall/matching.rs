//! Which indexed words a typed word stands for (FT-2011): itself, a longer
//! word it starts, or a word it is a typo of. A word never matches in the
//! middle of another one, so `SOK` does not find `IsoKron`.

use super::words::Lexicon;

/// A shorter word than this matches only as itself.
const PREFIX_MIN: usize = 3;
/// Words of these lengths may have one wrong letter; longer ones two.
const ONE_TYPO: std::ops::RangeInclusive<usize> = 4..=7;
/// Typos are looked for only when fewer passages than this hold the word or
/// one it starts.
const ENOUGH: u32 = 3;
/// The most words one typed word stands for, so a short prefix stays cheap.
const MOST: usize = 64;

/// What a match by a longer word or by a typo is worth, next to the word.
const PREFIX_WORTH: f64 = 0.6;
const TYPO_WORTH: f64 = 0.4;

/// One indexed word a typed word stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    pub word: u32,
    pub worth: f64,
}

/// The indexed words `term` stands for, best first: at most one exact word,
/// then longer words, then typos.
pub fn matches(words: &Lexicon, term: &str, portal: bool) -> Vec<Match> {
    let len = term.chars().count();
    let mut out = Vec::new();
    let mut held = 0u32;
    if let Some(word) = words.get(term) {
        held = words.passages_with(word, portal);
        if held > 0 {
            out.push(Match { word, worth: 1.0 });
        }
    }
    // a number stands only for itself: `12` is not `120`
    if len < PREFIX_MIN || term.bytes().all(|b| b.is_ascii_digit()) {
        return out;
    }
    let mut longer: Vec<(u32, u32)> = words
        .iter()
        .filter(|(w, _)| w.len() > term.len() && w.starts_with(term))
        .map(|(_, id)| (words.passages_with(id, portal), id))
        .filter(|(n, _)| *n > 0)
        .collect();
    // the commonest first, then by number, so an answer never changes order
    longer.sort_by_key(|&(n, id)| (std::cmp::Reverse(n), id));
    for (n, word) in longer.into_iter().take(MOST) {
        held = held.saturating_add(n);
        out.push(Match {
            word,
            worth: PREFIX_WORTH,
        });
    }
    let allowed = match len {
        l if l < *ONE_TYPO.start() => 0,
        l if ONE_TYPO.contains(&l) => 1,
        _ => 2,
    };
    if held >= ENOUGH || allowed == 0 {
        return out;
    }
    let typed: Vec<char> = term.chars().collect();
    let mut near: Vec<(usize, u32)> = words
        .iter()
        .filter(|(w, id)| {
            words.passages_with(*id, portal) > 0
                && !out.iter().any(|m| m.word == *id)
                && w.len() > 2
        })
        .filter_map(|(w, id)| {
            let w: Vec<char> = w.chars().collect();
            (w.len().abs_diff(typed.len()) <= allowed)
                .then(|| distance(&typed, &w))
                .filter(|d| *d <= allowed)
                .map(|d| (d, id))
        })
        .collect();
    near.sort_unstable();
    out.extend(near.into_iter().take(MOST).map(|(d, word)| Match {
        word,
        worth: TYPO_WORTH / d.max(1) as f64,
    }));
    out
}

/// Letters to add, drop, change or swap with the next to get from `a` to `b`.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            row[j] = (last[j] + 1).min(row[j - 1] + 1).min(last[j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lexicon(passages: &[&str]) -> Lexicon {
        let mut l = Lexicon::default();
        for p in passages {
            l.add(p.split(' ').map(str::to_owned), false);
        }
        l
    }

    fn found(l: &Lexicon, term: &str) -> Vec<(u32, f64)> {
        matches(l, term, false)
            .iter()
            .map(|m| (m.word, m.worth))
            .collect()
    }

    #[test]
    fn a_typo_and_a_start_of_word_find_it() {
        let l = lexicon(&["tentacle reports", "isokron platform"]);
        let t = l.get("tentacle").unwrap();
        assert_eq!(found(&l, "tentacel"), [(t, TYPO_WORTH)]);
        assert_eq!(found(&l, "tentac"), [(t, PREFIX_WORTH)]);
        assert_eq!(found(&l, "tentacle"), [(t, 1.0)]);
        // never the middle of a word
        assert!(found(&l, "sok").is_empty());
        assert!(found(&l, "acle").is_empty());
    }

    #[test]
    fn short_words_and_numbers_stand_for_themselves() {
        let l = lexicon(&["ft 120 sad"]);
        assert!(found(&l, "12").is_empty());
        assert!(found(&l, "sod").is_empty());
    }

    #[test]
    fn distance_counts_a_swap_as_one() {
        let c = |s: &str| s.chars().collect::<Vec<_>>();
        assert_eq!(distance(&c("tentacel"), &c("tentacle")), 1);
        assert_eq!(distance(&c("braker"), &c("breaker")), 1);
        assert_eq!(distance(&c("pump"), &c("sump")), 1);
        assert_eq!(distance(&c("abc"), &c("abc")), 0);
    }
}
