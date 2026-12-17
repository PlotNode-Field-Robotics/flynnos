//! Write receipts (FT-204): where a write sits on the chain.
//!
//! Every write result carries one block, built here so the MCP tools and the
//! Portal command route say the same thing:
//!
//! ```json
//! {"seq_first": 41, "seq_last": 43, "record_hash": "<64 hex>",
//!  "tree_size": 44, "checkpoint": null}
//! ```
//!
//! - `seq_first`..`seq_last`: the records of the batch, the seal last.
//! - `record_hash`: the chain hash of the record at `seq_last`, in full.
//! - `tree_size`: `seq_last + 1`. A custody checkpoint (FT-201) is an RFC 6962
//!   tree with one leaf per record in `seq` order, so its size is the record
//!   count; the smallest tree that holds this write has `seq_last + 1`
//!   leaves, and any checkpoint of at least that size covers it.
//! - `checkpoint`: `null` until a signed checkpoint covers the write, then
//!   `{size, origin, path?}` of the newest one (see [`CheckpointIndex`]).
//!
//! ## From a receipt to an inclusion proof
//!
//! The leaf index of the write's last record is `seq_last` (leaves are
//! numbered from 0 in `seq` order, and `seq` starts at 0). The leaf data is
//! the 32 raw bytes of `record_hash` (not the hex text), so the leaf hash is
//! `SHA-256(0x00 || raw hash)`. To prove inclusion in a checkpoint of size
//! `N >= tree_size`, a client asks for the RFC 6962 audit path of leaf
//! `seq_last` in the tree of size `N` and checks it against the signed root
//! in that checkpoint. Every earlier record of the batch is proven the same
//! way from its own `seq`.

use serde_json::{Value, json};
use std::sync::OnceLock;

/// Which checkpoint covers a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointRef {
    /// Records the checkpoint covers (its tree size).
    pub size: u64,
    /// The checkpoint's origin line.
    pub origin: String,
    /// Where the checkpoint file is, if the index knows.
    pub path: Option<String>,
}

/// The extension point for FT-201. The checkpoint writer installs an index
/// once at start-up with [`install_checkpoint_index`]; receipts then report
/// the newest checkpoint of at least `tree_size` records, or `None` when
/// none covers the write yet. Until one is installed every receipt says
/// `checkpoint: null`.
pub trait CheckpointIndex: Send + Sync {
    fn newest_covering(&self, tree_size: u64) -> Option<CheckpointRef>;
}

static INDEX: OnceLock<Box<dyn CheckpointIndex>> = OnceLock::new();

/// Install the process-wide checkpoint index. False if one is already set.
pub fn install_checkpoint_index(index: Box<dyn CheckpointIndex>) -> bool {
    INDEX.set(index).is_ok()
}

/// Where a write sits on the chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteReceipt {
    pub seq_first: u64,
    pub seq_last: u64,
    /// Chain hash of the record at `seq_last`, 64 hex.
    pub record_hash: String,
    /// `seq_last + 1`.
    pub tree_size: u64,
}

impl WriteReceipt {
    /// From a batch's first `seq`, its record count (the seal included) and
    /// the full hex chain hash of its last record.
    pub fn new(first_seq: u64, count: u32, last_hash: &str) -> WriteReceipt {
        let seq_last = first_seq + u64::from(count.max(1)) - 1;
        WriteReceipt {
            seq_first: first_seq,
            seq_last,
            record_hash: last_hash.to_owned(),
            tree_size: seq_last + 1,
        }
    }

    pub fn to_json(&self) -> Value {
        let checkpoint = INDEX
            .get()
            .and_then(|i| i.newest_covering(self.tree_size))
            .map_or(Value::Null, |c| {
                let mut o = json!({"size": c.size, "origin": c.origin});
                if let Some(p) = c.path {
                    o["path"] = json!(p);
                }
                o
            });
        json!({
            "seq_first": self.seq_first,
            "seq_last": self.seq_last,
            "record_hash": self.record_hash,
            "tree_size": self.tree_size,
            "checkpoint": checkpoint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_shape() {
        let r = WriteReceipt::new(10, 3, &"ab".repeat(32));
        assert_eq!((r.seq_first, r.seq_last, r.tree_size), (10, 12, 13));
        let j = r.to_json();
        assert_eq!(j["record_hash"].as_str().map(str::len), Some(64));
        assert!(j["checkpoint"].is_null());
    }
}
