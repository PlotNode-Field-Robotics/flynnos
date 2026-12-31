//! Who last changed an article's text, and whether anyone did after Flynn
//! pinned it (FT-1878).
//!
//! The text is the fields (not the marks `pinned`, `favorite`, `reviewed`, `cover`
//! and `tags`) and, for a `words` article, its attached parts: attaching or
//! detaching one moves neither the item's version nor its last editor.
//!
//! "After the pin" is ledger order, never a clock: a change counts when its
//! ledger position is past that of the newest write that turned `pinned` on,
//! and someone other than Flynn made it. Pinning again starts over.

use crate::review::{by_flynn, writer_is_flynn};
use crate::util::{flag, text};
use flynnos_items::model::{ATTACHMENT, Event, ItemState, View, id_of_ref};
use serde_json::{Value, json};

const MARKS: &[&str] = &["pinned", "favorite", "reviewed", "tags", "cover"];

/// One change to the text.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub by: String,
    pub at: i64,
    /// `edited`, `part added`, `part removed` or `part replaced`.
    pub what: &'static str,
}

impl Change {
    pub fn to_json(&self) -> Value {
        json!({"by": self.by, "at": self.at, "what": self.what})
    }
}

/// An article's last text change, and the last one after the pin.
#[derive(Debug, Clone, PartialEq)]
pub struct TextChanges {
    pub last: Change,
    /// Pinned, and someone other than Flynn changed the text since.
    pub since_pin: Option<Change>,
}

/// Was the write holding ledger position `seq` Flynn's own?
fn flynn_wrote(view: &View, seq: u64) -> bool {
    view.journal
        .values()
        .rev()
        .find(|j| j.first_seq <= seq)
        .is_some_and(|j| seq < j.first_seq + u64::from(j.count) && writer_is_flynn(&j.blob.parse()))
}

/// Work out the text changes of article `it`.
pub fn of(view: &View, it: &ItemState) -> TextChanges {
    let pin = flag(it, "pinned")
        .then(|| {
            it.history.iter().rev().find(|h| match &h.ev {
                Event::Patched { set, before, .. } => {
                    set.get("pinned") == Some(&Value::Bool(true))
                        && before.get("pinned") != Some(&Value::Bool(true))
                }
                Event::Created { fields, .. } => fields.get("pinned") == Some(&Value::Bool(true)),
                _ => false,
            })
        })
        .flatten()
        .map(|h| h.seq);
    let after = |seq: u64| pin.is_some_and(|p| seq > p);

    // (ledger position, change, made by someone else than Flynn after the pin)
    let mut changes: Vec<(u64, Change, bool)> = Vec::new();
    for h in &it.history {
        let is_text = match &h.ev {
            Event::Created { .. } => true,
            Event::Patched { set, unset, .. } => set
                .keys()
                .chain(unset.iter())
                .any(|f| !MARKS.contains(&f.as_str())),
            _ => false,
        };
        if is_text {
            let c = Change {
                by: h.meta.agent.clone(),
                at: h.meta.t,
                what: "edited",
            };
            changes.push((h.seq, c, after(h.seq) && !by_flynn(view, h)));
        }
    }
    if text(it, "type") == Some("words") {
        // part names seen so far: the same name again replaces the part
        let mut names: Vec<&str> = Vec::new();
        for l in view.links.records() {
            if l.ty != ATTACHMENT || id_of_ref(&l.from) != Some(it.id) {
                continue;
            }
            let name = l
                .meta
                .as_ref()
                .and_then(|m| m.get("filename"))
                .and_then(Value::as_str)
                .unwrap_or("file");
            let what = if names.contains(&name) {
                "part replaced"
            } else {
                "part added"
            };
            names.push(name);
            let mut push = |seq: u64, by: &str, at: i64, what| {
                let c = Change {
                    by: by.to_owned(),
                    at,
                    what,
                };
                changes.push((seq, c, after(seq) && !flynn_wrote(view, seq)));
            };
            push(l.seq, &l.by, l.at, what);
            if let Some(r) = &l.removed {
                push(r.seq, &r.by, r.at, "part removed");
            }
        }
    }
    changes.sort_by_key(|c| c.0);
    TextChanges {
        since_pin: changes.iter().rev().find(|c| c.2).map(|c| c.1.clone()),
        last: changes.pop().map_or_else(
            || Change {
                by: it.updated.agent.clone(),
                at: it.updated.t,
                what: "edited",
            },
            |c| c.1,
        ),
    }
}
