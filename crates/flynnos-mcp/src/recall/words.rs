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
    pub fn add(&mut self, words: impl IntoIterator<Item = String>) -> (Counts, u32) {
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
        self.letters += word.len();
        id
    }

    /// Take one passage's words off the passage counts, when it is re-indexed.
    /// A word no passage holds any more keeps its number.
    pub fn remove(&mut self, counts: &Counts) {
        for c in counts.0.iter() {
            let df = &mut self.df[c.word as usize];
            *df = df.saturating_sub(1);
        }
    }

    /// The words of one passage with how often each is there, by word.
    #[cfg(test)]
    pub fn spelled(&self, counts: &Counts) -> std::collections::BTreeMap<&str, (u32, u32)> {
        self.ids
            .iter()
            .filter_map(|(w, &id)| {
                counts
                    .times(id)
                    .map(|t| (&**w, (t, self.passages_with(id))))
            })
            .collect()
    }

    /// About how much memory the list takes.
    pub fn bytes(&self) -> usize {
        // one allocation, one table slot (with its spare room) and one count
        self.letters + self.ids.len() * 52
    }

    /// Every word ever indexed, with its number.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> {
        self.ids.iter().map(|(w, &id)| (&**w, id))
    }

    /// The number of `word`, if any passage ever held it.
    pub fn get(&self, word: &str) -> Option<u32> {
        self.ids.get(word).copied()
    }

    /// How many passages hold word number `id`.
    pub fn passages_with(&self, id: u32) -> u32 {
        self.df.get(id as usize).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_word_is_stored_once_and_counted_per_passage() {
        let mut l = Lexicon::default();
        let (a, len) = l.add(words("pump valve pump"));
        let (b, _) = l.add(words("valve"));
        assert_eq!(len, 3);
        let pump = l.get("pump").unwrap();
        let valve = l.get("valve").unwrap();
        assert_eq!((a.times(pump), a.times(valve)), (Some(2), Some(1)));
        assert_eq!(b.times(pump), None);
        assert_eq!((l.passages_with(pump), l.passages_with(valve)), (1, 2));
        assert_eq!(l.get("tank"), None);
        l.remove(&a);
        assert_eq!((l.passages_with(pump), l.passages_with(valve)), (0, 1));
    }
}
