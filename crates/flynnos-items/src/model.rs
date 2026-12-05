//! Ledger events and the read model (the TRAIL projection).
//!
//! Every write is a DISC batch: the item, claim and comment events, then one
//! receipt event that carries the idempotency key, the request hash and the
//! first answer. The [`View`] is rebuilt by folding the events (TRAIL), and
//! the store applies new events to it one batch at a time.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use trail::{Entry, Projection};

pub type FieldMap = Map<String, Value>;

/// Ledger record kinds (u16) of this crate.
pub mod kinds {
    pub const CREATED: u16 = 16;
    pub const PATCHED: u16 = 17;
    pub const MOVED: u16 = 18;
    pub const LINK_ADDED: u16 = 19;
    pub const LINK_REMOVED: u16 = 20;
    pub const CLOSED: u16 = 21;
    pub const REOPENED: u16 = 22;
    pub const VOIDED: u16 = 23;
    pub const CLAIM_ACQUIRED: u16 = 24;
    pub const CLAIM_RENEWED: u16 = 25;
    pub const CLAIM_RELEASED: u16 = 26;
    pub const COMMENTED: u16 = 27;
    pub const JOURNAL: u16 = 28;
    pub const ALL: [u16; 13] = [16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28];
}

/// Stream number spaces, so an item's version counts only its own events.
pub const CLAIM_BASE: u64 = 1 << 60;
pub const COMMENT_BASE: u64 = 2 << 60;
pub const JOURNAL_BASE: u64 = 3 << 60;

/// Who wrote. Self-asserted for now (from config or transport).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Actor {
    pub agent: String,
    pub session: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Link {
    pub ty: String,
    pub to: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub rc: u64, // the write (journal) number this event belongs to
    pub t: i64,
    pub agent: String,
    pub session: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub enum Event {
    Created {
        kind: String,
        fields: FieldMap,
        parent: Option<u64>,
        links: Vec<Link>,
    },
    Patched {
        set: FieldMap,
        unset: Vec<String>,
        before: FieldMap,
    },
    Moved {
        from: Option<u64>,
        to: Option<u64>,
    },
    LinkAdded {
        link: Link,
    },
    LinkRemoved {
        link: Link,
    },
    Closed {
        resolution: Option<String>,
    },
    Reopened {
        was: Option<String>,
    },
    Voided {},
    ClaimAcquired {
        claim: u64,
        items: Vec<(u64, u32)>,
        token_hash: String,
        ttl_ms: i64,
        expires_ms: i64,
        note: Option<String>,
    },
    ClaimRenewed {
        claim: u64,
        expires_ms: i64,
    },
    ClaimReleased {
        claim: u64,
    },
    Commented {
        item: u64,
        no: u64,
        body: String,
    },
    /// An opaque record the write engine on top of this store keeps in the
    /// same DISC batch as the writes it describes (intent, key binding,
    /// receipt). The store never reads `blob`.
    Journal {
        no: u64,
        blob: Value,
        touched: Vec<(u64, u32)>,
        first_seq: u64,
        count: u32,
    },
}

impl Event {
    pub fn kind_no(&self) -> u16 {
        use kinds::*;
        match self {
            Event::Created { .. } => CREATED,
            Event::Patched { .. } => PATCHED,
            Event::Moved { .. } => MOVED,
            Event::LinkAdded { .. } => LINK_ADDED,
            Event::LinkRemoved { .. } => LINK_REMOVED,
            Event::Closed { .. } => CLOSED,
            Event::Reopened { .. } => REOPENED,
            Event::Voided {} => VOIDED,
            Event::ClaimAcquired { .. } => CLAIM_ACQUIRED,
            Event::ClaimRenewed { .. } => CLAIM_RENEWED,
            Event::ClaimReleased { .. } => CLAIM_RELEASED,
            Event::Commented { .. } => COMMENTED,
            Event::Journal { .. } => JOURNAL,
        }
    }

    /// The JSON Pointers (into an item as `get` returns it) this event changed.
    pub fn changed(&self) -> Vec<String> {
        match self {
            Event::Created {
                fields,
                parent,
                links,
                ..
            } => {
                let mut v: Vec<String> = fields.keys().map(|k| format!("/fields/{k}")).collect();
                if parent.is_some() {
                    v.push("/parent".into());
                }
                if !links.is_empty() {
                    v.push("/links".into());
                }
                v
            }
            Event::Patched { set, unset, .. } => set
                .keys()
                .chain(unset.iter())
                .map(|k| format!("/fields/{k}"))
                .collect(),
            Event::Moved { .. } => vec!["/parent".into()],
            Event::LinkAdded { .. } | Event::LinkRemoved { .. } => vec!["/links".into()],
            Event::Closed { .. } | Event::Reopened { .. } => vec!["/closed".into()],
            Event::Voided {} => vec!["/voided".into()],
            _ => vec![],
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Event::Created { .. } => "create",
            Event::Patched { .. } => "update",
            Event::Moved { .. } => "move",
            Event::LinkAdded { .. } => "link",
            Event::LinkRemoved { .. } => "unlink",
            Event::Closed { .. } => "close",
            Event::Reopened { .. } => "reopen",
            Event::Voided {} => "void",
            Event::ClaimAcquired { .. } => "claim",
            Event::ClaimRenewed { .. } => "renew",
            Event::ClaimReleased { .. } => "release",
            Event::Commented { .. } => "comment",
            Event::Journal { .. } => "journal",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    pub m: Meta,
    #[serde(flatten)]
    pub ev: Event,
}

impl Payload {
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("payload serializes")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Closed {
    pub resolution: Option<String>,
    pub t: i64,
    pub agent: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HistEntry {
    pub version: u32,
    pub seq: u64,
    pub meta: Meta,
    pub ev: Event,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemState {
    pub id: u64,
    pub kind: String,
    pub fields: FieldMap,
    pub parent: Option<u64>,
    pub links: Vec<Link>,
    pub closed: Option<Closed>,
    pub voided: bool,
    pub version: u32,
    pub created: Meta,
    pub updated: Meta,
    pub history: Vec<HistEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub no: u64,
    pub seq: u64,
    pub item: u64,
    pub body: String,
    pub meta: Meta,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClaimRec {
    pub no: u64,
    /// the write (journal number) and ledger seq that made the claim
    pub rc: u64,
    pub seq: u64,
    pub holder: Actor,
    pub token_hash: String,
    /// item id -> the generation this claim holds it at
    pub items: BTreeMap<u64, u32>,
    pub acquired_ms: i64,
    pub ttl_ms: i64,
    pub expires_ms: i64,
    pub released: bool,
    pub note: Option<String>,
}

impl ClaimRec {
    pub fn live(&self, now: i64) -> bool {
        !self.released && self.expires_ms > now
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct JournalRec {
    pub no: u64,
    pub meta: Meta,
    pub blob: Value,
    /// item id -> the version the batch left it at
    pub touched: BTreeMap<u64, u32>,
    pub first_seq: u64,
    pub count: u32,
}

/// The read model. Pure fold of the ledger.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct View {
    pub items: BTreeMap<u64, ItemState>,
    pub children: BTreeMap<u64, BTreeSet<u64>>,
    /// target id -> (link type, source id)
    pub inbound: BTreeMap<u64, BTreeSet<(String, u64)>>,
    pub comments: BTreeMap<u64, Vec<Comment>>,
    pub claims: BTreeMap<u64, ClaimRec>,
    /// item id -> newest claim number holding it
    pub item_claim: BTreeMap<u64, u64>,
    /// item id -> current generation (rises on every acquire)
    pub item_gen: BTreeMap<u64, u32>,
    pub journal: BTreeMap<u64, JournalRec>,
    pub next_item: u64,
    pub next_claim: u64,
    pub next_comment: u64,
    pub next_jn: u64,
    pub last_seq: u64,
    /// ledger seqs whose payload could not be read
    pub bad: Vec<u64>,
}

impl View {
    pub fn live_claim(&self, item: u64, now: i64) -> Option<&ClaimRec> {
        let c = self.claims.get(self.item_claim.get(&item)?)?;
        if c.live(now) && c.items.get(&item) == self.item_gen.get(&item) {
            Some(c)
        } else {
            None
        }
    }

    pub fn is_open(&self, id: u64) -> bool {
        self.items
            .get(&id)
            .is_some_and(|i| i.closed.is_none() && !i.voided)
    }

    /// Open items that still block `id` (a `blocks` link from them to it).
    pub fn open_blockers(&self, id: u64) -> Vec<u64> {
        self.inbound
            .get(&id)
            .map(|s| {
                s.iter()
                    .filter(|(t, from)| t == "blocks" && self.is_open(*from))
                    .map(|(_, f)| *f)
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The projection TRAIL folds.
pub struct ItemsProjection;

impl Projection for ItemsProjection {
    type State = View;
    fn empty() -> View {
        View {
            next_item: 1,
            next_claim: 1,
            next_comment: 1,
            next_jn: 1,
            ..View::default()
        }
    }
    fn apply(v: &mut View, e: &Entry) {
        v.last_seq = e.seq;
        let Ok(p) = serde_json::from_slice::<Payload>(&e.payload) else {
            v.bad.push(e.seq);
            return;
        };
        let Payload { m, ev } = p;
        // The item this event belongs to (its stream), for item events.
        let id = e.stream;
        match &ev {
            Event::Created {
                kind,
                fields,
                parent,
                links,
            } => {
                let st = ItemState {
                    id,
                    kind: kind.clone(),
                    fields: fields.clone(),
                    parent: *parent,
                    links: links.clone(),
                    closed: None,
                    voided: false,
                    version: 1,
                    created: m.clone(),
                    updated: m.clone(),
                    history: vec![HistEntry {
                        version: 1,
                        seq: e.seq,
                        meta: m.clone(),
                        ev: ev.clone(),
                    }],
                };
                if let Some(p) = parent {
                    v.children.entry(*p).or_default().insert(id);
                }
                for l in links {
                    v.inbound
                        .entry(l.to)
                        .or_default()
                        .insert((l.ty.clone(), id));
                }
                v.next_item = v.next_item.max(id + 1);
                v.items.insert(id, st);
            }
            Event::Patched { .. }
            | Event::Moved { .. }
            | Event::LinkAdded { .. }
            | Event::LinkRemoved { .. }
            | Event::Closed { .. }
            | Event::Reopened { .. }
            | Event::Voided {} => {
                let Some(it) = v.items.get_mut(&id) else {
                    v.bad.push(e.seq);
                    return;
                };
                it.version += 1;
                it.updated = m.clone();
                match &ev {
                    Event::Patched { set, unset, .. } => {
                        for (k, x) in set {
                            it.fields.insert(k.clone(), x.clone());
                        }
                        for k in unset {
                            it.fields.remove(k);
                        }
                    }
                    Event::Moved { from, to } => {
                        it.parent = *to;
                        if let Some(f) = from
                            && let Some(s) = v.children.get_mut(f)
                        {
                            s.remove(&id);
                        }
                        if let Some(t) = to {
                            v.children.entry(*t).or_default().insert(id);
                        }
                    }
                    Event::LinkAdded { link } => {
                        it.links.push(link.clone());
                        v.inbound
                            .entry(link.to)
                            .or_default()
                            .insert((link.ty.clone(), id));
                    }
                    Event::LinkRemoved { link } => {
                        it.links.retain(|l| l != link);
                        if let Some(s) = v.inbound.get_mut(&link.to) {
                            s.remove(&(link.ty.clone(), id));
                        }
                    }
                    Event::Closed { resolution } => {
                        it.closed = Some(Closed {
                            resolution: resolution.clone(),
                            t: m.t,
                            agent: m.agent.clone(),
                        });
                    }
                    Event::Reopened { .. } => it.closed = None,
                    Event::Voided {} => it.voided = true,
                    _ => {}
                }
                let ver = it.version;
                it.history.push(HistEntry {
                    version: ver,
                    seq: e.seq,
                    meta: m,
                    ev,
                });
            }
            Event::ClaimAcquired {
                claim,
                items,
                token_hash,
                ttl_ms,
                expires_ms,
                note,
            } => {
                let items: BTreeMap<u64, u32> = items.iter().copied().collect();
                for (item, gen_no) in &items {
                    v.item_claim.insert(*item, *claim);
                    let g = v.item_gen.entry(*item).or_insert(0);
                    *g = (*g).max(*gen_no);
                }
                v.claims.insert(
                    *claim,
                    ClaimRec {
                        no: *claim,
                        rc: m.rc,
                        seq: e.seq,
                        holder: Actor {
                            agent: m.agent.clone(),
                            session: m.session.clone(),
                        },
                        token_hash: token_hash.clone(),
                        items: items.clone(),
                        acquired_ms: m.t,
                        ttl_ms: *ttl_ms,
                        expires_ms: *expires_ms,
                        released: false,
                        note: note.clone(),
                    },
                );
                v.next_claim = v.next_claim.max(claim + 1);
            }
            Event::ClaimRenewed { claim, expires_ms } => {
                if let Some(c) = v.claims.get_mut(claim) {
                    c.expires_ms = *expires_ms;
                } else {
                    v.bad.push(e.seq);
                }
            }
            Event::ClaimReleased { claim } => {
                if let Some(c) = v.claims.get_mut(claim) {
                    c.released = true;
                } else {
                    v.bad.push(e.seq);
                }
            }
            Event::Commented { item, no, body } => {
                v.comments.entry(*item).or_default().push(Comment {
                    no: *no,
                    seq: e.seq,
                    item: *item,
                    body: body.clone(),
                    meta: m,
                });
                v.next_comment = v.next_comment.max(no + 1);
            }
            Event::Journal {
                no,
                blob,
                touched,
                first_seq,
                count,
            } => {
                v.journal.insert(
                    *no,
                    JournalRec {
                        no: *no,
                        meta: m,
                        blob: blob.clone(),
                        touched: touched.iter().copied().collect(),
                        first_seq: *first_seq,
                        count: *count,
                    },
                );
                v.next_jn = v.next_jn.max(no + 1);
            }
        }
    }
}
