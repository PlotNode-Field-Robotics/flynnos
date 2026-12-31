//! One word list for the whole index. A passage holds numbers into it, so a
//! word is stored once however many passages use it (FT-2011: the service has
//! a hard memory limit, FT-1913).

use std::collections::HashMap;

/// Every indexed word, each with a number, and how many passages hold it.
#[derive(Debug, Default)]
pub struct Lexicon {
    ids: HashMap<Box<str>, u32>,
    /// by word number
    df: Vec<u32>,
    /// of those, the passages only the Portal searches: `recall` counts
    /// without them, so they cannot change its ranking
    portal: Vec<u32>,
    /// the letters of all words together
    letters: usize,
}

/// One word of one passage: its number and how often it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    pub word: u32,
    pub times: u32,
}

/// The words of one passage, in word number order.
#[derive(Clone, Debug, Default)]
pub struct Counts(Box<[Count]>);

impl Counts {
    /// About how much memory these counts take.
    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.0) + 16
    }

    /// Take the new word numbers from [`Lexicon::compact`]. Their order is
    /// the old one, so the list stays sorted.
    pub fn renumber(&mut self, new: &[u32]) {
        for c in self.0.iter_mut() {
            c.word = new[c.word as usize];
        }
    }

    /// How often word `word` is in this passage.
    pub fn times(&self, word: u32) -> Option<u32> {
        self.0
            .binary_search_by_key(&word, |c| c.word)
            .ok()
            .map(|i| self.0[i].times)
    }
}

impl Lexicon {
    /// Count the words of one passage and add it to each word's passage
    /// count. Returns the counts and the passage's length in words.
    pub fn add(&mut self, words: impl IntoIterator<Item = String>, portal: bool) -> (Counts, u32) {
        let mut ids: Vec<u32> = words.into_iter().map(|w| self.id_of(&w)).collect();
        let len = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        ids.sort_unstable();
        let mut counts: Vec<Count> = Vec::new();
        for id in ids {
            match counts.last_mut() {
                Some(c) if c.word == id => c.times += 1,
                _ => counts.push(Count { word: id, times: 1 }),
            }
        }
        for c in &counts {
            self.df[c.word as usize] += 1;
            self.portal[c.word as usize] += u32::from(portal);
        }
        (Counts(counts.into_boxed_slice()), len)
    }

    fn id_of(&mut self, word: &str) -> u32 {
        if let Some(&id) = self.ids.get(word) {
            return id;
        }
        let id = u32::try_from(self.df.len()).unwrap_or(u32::MAX);
        self.ids.insert(word.into(), id);
        self.df.push(0);
        self.portal.push(0);
        self.letters += word.len();
        id
    }

    /// Take one passage's words off the passage counts, when it is re-indexed.
    /// A word no passage holds any more keeps its number.
    pub fn remove(&mut self, counts: &Counts, portal: bool) {
        for c in counts.0.iter() {
            let df = &mut self.df[c.word as usize];
            *df = df.saturating_sub(1);
            let only = &mut self.portal[c.word as usize];
            *only = only.saturating_sub(u32::from(portal));
        }
    }

    /// Drop the words no passage holds any more, once there are at least
    /// `least` of them and they are a quarter of the list: edits would else
    /// grow it for as long as the service runs. Returns each old number's new
    /// one, for [`Counts::renumber`].
    pub fn compact(&mut self, least: usize) -> Option<Vec<u32>> {
        let dead = self.df.iter().filter(|n| **n == 0).count();
        if dead < least || dead * 4 < self.df.len() {
            return None;
        }
        let mut new = vec![u32::MAX; self.df.len()];
        let (mut df, mut portal) = (Vec::new(), Vec::new());
        for (old, (&n, &only)) in self.df.iter().zip(&self.portal).enumerate() {
            if n > 0 {
                new[old] = u32::try_from(df.len()).unwrap_or(u32::MAX);
                df.push(n);
                portal.push(only);
            }
        }
        self.ids.retain(|_, id| {
            *id = new[*id as usize];
            *id != u32::MAX
        });
        self.ids.shrink_to_fit();
        self.letters = self.ids.keys().map(|w| w.len()).sum();
        self.df = df;
        self.portal = portal;
        Some(new)
    }

    /// The words of one passage with how often each is there, by word.
    #[cfg(test)]
    pub fn spelled(&self, counts: &Counts) -> std::collections::BTreeMap<&str, (u32, u32)> {
        self.ids
            .iter()
            .filter_map(|(w, &id)| {
                counts
                    .times(id)
                    .map(|t| (&**w, (t, self.passages_with(id, true))))
            })
            .collect()
    }

    /// About how much memory the list takes.
    pub fn bytes(&self) -> usize {
        // the table with its spare room, one allocation a word, two counts
        self.letters
            + self.ids.capacity() * (std::mem::size_of::<(Box<str>, u32)>() + 1) * 8 / 7
            + self.ids.len() * 16
            + (self.df.capacity() + self.portal.capacity()) * 4
    }

    /// Every word ever indexed, with its number.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> {
        self.ids.iter().map(|(w, &id)| (&**w, id))
    }

    /// The number of `word`, if any passage ever held it.
    pub fn get(&self, word: &str) -> Option<u32> {
        self.ids.get(word).copied()
    }

    /// How many passages hold word number `id`; with `portal`, the ones only
    /// the Portal searches too.
    pub fn passages_with(&self, id: u32, portal: bool) -> u32 {
        let at = |v: &[u32]| v.get(id as usize).copied().unwrap_or(0);
        if portal {
            at(&self.df)
        } else {
            at(&self.df).saturating_sub(at(&self.portal))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn words_no_passage_holds_are_dropped_and_the_rest_renumbered() {
        let mut l = Lexicon::default();
        let (old, _) = l.add(words("pump valve tank"), false);
        let (mut kept, _) = l.add(words("seal valve"), false);
        l.remove(&old, false);
        assert!(l.compact(3).is_none(), "two dead words are under the floor");
        let new = l.compact(1).expect("half the list is dead");
        kept.renumber(&new);
        assert_eq!((l.get("pump"), l.get("tank")), (None, None));
        for w in ["seal", "valve"] {
            let id = l.get(w).unwrap();
            assert_eq!((kept.times(id), l.passages_with(id, true)), (Some(1), 1));
        }
    }

    #[test]
    fn a_word_is_stored_once_and_counted_per_passage() {
        let mut l = Lexicon::default();
        let (a, len) = l.add(words("pump valve pump"), false);
        let (b, _) = l.add(words("valve"), true);
        assert_eq!(len, 3);
        let pump = l.get("pump").unwrap();
        let valve = l.get("valve").unwrap();
        assert_eq!((a.times(pump), a.times(valve)), (Some(2), Some(1)));
        assert_eq!(b.times(pump), None);
        assert_eq!(
            (l.passages_with(pump, true), l.passages_with(valve, true)),
            (1, 2)
        );
        assert_eq!(l.passages_with(valve, false), 1);
        assert_eq!(l.get("tank"), None);
        l.remove(&a, false);
        assert_eq!(
            (l.passages_with(pump, true), l.passages_with(valve, true)),
            (0, 1)
        );
    }
}
