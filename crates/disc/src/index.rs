//! The compact indexes of [`crate::State`] (FT-1913): neither holds a key the
//! state already has.

use alloc::vec;
use alloc::vec::Vec;

/// A hash table of record numbers, four bytes a slot. The key of an entry is a
/// 32-byte hash the state already holds for that record: every call takes a
/// function that gives it.
///
/// Entries go in with ascending `seq` and only the newest can be taken out
/// again. With linear probing that needs no tombstones: nothing inserted
/// earlier ever probed past the slot of the newest entry.
#[derive(Clone, Debug, Default)]
pub(crate) struct SeqIndex {
    /// `seq + 1`, or 0 for a free slot; the length is 0 or a power of two.
    slots: Vec<u32>,
    len: usize,
}

/// Two indexes are equal when they hold the same records, whatever their size.
impl PartialEq for SeqIndex {
    fn eq(&self, other: &SeqIndex) -> bool {
        self.len == other.len && self.sorted() == other.sorted()
    }
}

impl Eq for SeqIndex {}

impl SeqIndex {
    fn sorted(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.slots.iter().copied().filter(|&s| s != 0).collect();
        v.sort_unstable();
        v
    }

    /// The keys are hashes, so their first bytes spread well enough.
    fn home(&self, key: &[u8; 32]) -> usize {
        // a model checker need not explore every slot: any home is correct
        #[allow(unexpected_cfgs)]
        if cfg!(kani) {
            return 0;
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&key[..8]);
        (u64::from_le_bytes(b) as usize) & (self.slots.len() - 1)
    }

    /// The `seq` whose key is `key`.
    pub(crate) fn get<'a>(
        &self,
        key: &[u8; 32],
        key_of: impl Fn(usize) -> &'a [u8; 32],
    ) -> Option<u64> {
        if self.slots.is_empty() {
            return None;
        }
        let mut at = self.home(key);
        loop {
            match self.slots[at] {
                0 => return None,
                s if key_of(s as usize - 1) == key => return Some(u64::from(s - 1)),
                _ => at = (at + 1) & (self.slots.len() - 1),
            }
        }
    }

    /// Add `seq`, which is above every `seq` held and whose key is not in the
    /// index.
    pub(crate) fn insert<'a>(&mut self, seq: u64, key_of: impl Fn(usize) -> &'a [u8; 32]) {
        let slot = u32::try_from(seq)
            .ok()
            .and_then(|s| s.checked_add(1))
            .expect("a ledger of at most u32::MAX - 1 records");
        // at most three quarters full, so a probe always finds a free slot
        if (self.len + 1) * 4 > self.slots.len() * 3 {
            let old = self.sorted();
            self.slots = vec![0; (self.slots.len() * 2).max(8)];
            for s in old {
                self.place(s, key_of(s as usize - 1));
            }
        }
        self.place(slot, key_of(slot as usize - 1));
        self.len += 1;
    }

    fn place(&mut self, slot: u32, key: &[u8; 32]) {
        let mut at = self.home(key);
        while self.slots[at] != 0 {
            at = (at + 1) & (self.slots.len() - 1);
        }
        self.slots[at] = slot;
    }

    /// Take out `seq`, the newest one held, whose key is `key`. Does nothing
    /// if it is not there.
    pub(crate) fn remove_newest(&mut self, seq: u64, key: &[u8; 32]) {
        if self.slots.is_empty() {
            return;
        }
        let mut at = self.home(key);
        while self.slots[at] != 0 {
            if u64::from(self.slots[at] - 1) == seq {
                self.slots[at] = 0;
                self.len -= 1;
                return;
            }
            at = (at + 1) & (self.slots.len() - 1);
        }
    }

    /// Bytes of the table.
    pub(crate) fn table_bytes(&self) -> usize {
        self.slots.capacity() * core::mem::size_of::<u32>()
    }
}

/// The `seq` list of one stream. Most streams have one record, which needs no
/// block of its own. `Many` holds none or at least two, so equal lists are
/// equal values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seqs {
    One(u64),
    Many(Vec<u64>),
}

impl Default for Seqs {
    fn default() -> Seqs {
        Seqs::Many(Vec::new())
    }
}

impl Seqs {
    pub(crate) fn as_slice(&self) -> &[u64] {
        match self {
            Seqs::One(s) => core::slice::from_ref(s),
            Seqs::Many(v) => v,
        }
    }

    pub(crate) fn push(&mut self, seq: u64) {
        match self {
            Seqs::One(a) => *self = Seqs::Many(vec![*a, seq]),
            Seqs::Many(v) if v.is_empty() => *self = Seqs::One(seq),
            Seqs::Many(v) => v.push(seq),
        }
    }

    pub(crate) fn pop(&mut self) {
        match self {
            Seqs::One(_) => *self = Seqs::default(),
            Seqs::Many(v) => {
                v.pop();
                if let [one] = v[..] {
                    *self = Seqs::One(one);
                }
            }
        }
    }

    /// The capacity of the list's own block, in numbers.
    pub(crate) fn block_len(&self) -> usize {
        match self {
            Seqs::One(_) => 0,
            Seqs::Many(v) => v.capacity(),
        }
    }
}
