//! Ledger events and the read model (the TRAIL projection).
//!
//! Every write is a DISC batch: the item, claim and comment events, then one
//! receipt event that carries the idempotency key, the request hash and the
//! first answer. The [`View`] is rebuilt by folding the events (TRAIL), and
//! the store applies new events to it one batch at a time.

use crate::journal_blob::JournalBlob;
use disc_sha256::Sha256Digest;
use flynnos_links::{LinkBody, LinkIndex, LinkRecord, Ref, Removal};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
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
    pub const TAGGED: u16 = 29;
    pub const KIND_CHANGED: u16 = 30;
    /// A device action (docs/design/devices.md §5.2): the intent to run an op
    /// on a device, or what came of it.
    pub const DEVICE_ACTION: u16 = 31;
    /// A blob record (tickets-spec §6): stored bytes named by their hash,
    /// with size, sniffed media type, who first sent them and when.
    pub const BLOB_RECORDED: u16 = 32;
    /// A void taken back (FT-1003): the item is visible again.
    pub const UNVOIDED: u16 = 33;
    /// A stored file the owner had forgotten (FT-1554, F-103). Read only for
    /// now: no production code writes it, so that every build an updater can
    /// roll back to reads a ledger that holds one.
    pub const BLOB_FORGOTTEN: u16 = 34;
    pub const ALL: [u16; 19] = [
        16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34,
    ];

    /// The payload version events of `kind` are written at now. `Created`
    /// is at 2 (it carries its id prefix); the link records are at 2 (they
    /// are their own `LK-n` records with the source end named in the
    /// payload); every other record is at 1.
    pub fn current_sv(kind: u16) -> u16 {
        if kind == CREATED || kind == LINK_ADDED || kind == LINK_REMOVED {
            2
        } else {
            1
        }
    }
}

/// TRAIL upcaster for `Created` records: version 1 had no id prefix. Every
/// such item was an `E-n` or `T-n` item whose number was the bare ledger
/// stream; those are now the `FT-n` items (see [`crate::ids`]).
pub fn upcast_created_v1(payload: &[u8]) -> Result<Vec<u8>, trail::TrailError> {
    let mut v: Value =
        serde_json::from_slice(payload).map_err(|_| trail::TrailError::BadPayload {
            kind: kinds::CREATED,
            sv: 1,
        })?;
    let o = v.as_object_mut().ok_or(trail::TrailError::BadPayload {
        kind: kinds::CREATED,
        sv: 1,
    })?;
    o.entry("prefix")
        .or_insert_with(|| Value::String(crate::ids::LEGACY_PREFIX.into()));
    serde_json::to_vec(&v).map_err(|_| trail::TrailError::BadPayload {
        kind: kinds::CREATED,
        sv: 1,
    })
}

/// TRAIL upcasters for the link records (`LinkAdded` and `LinkRemoved`):
/// version 1 sat on the source item's stream and named the far end by its
/// internal number (`{"ty":"blocks","to":5}`). Version 2 names the far end by
/// its canonical text (`"FT-5"`, which also has room for `url:` and friends).
/// A version 2 payload with no `from` is such an old record: the projection
/// reads the source from the stream it sits on and numbers the link `LK-n` in
/// ledger order, so replaying an old ledger gives every old link a record.
fn upcast_link(kind: u16, payload: &[u8]) -> Result<Vec<u8>, trail::TrailError> {
    let bad = || trail::TrailError::BadPayload { kind, sv: 1 };
    let mut v: Value = serde_json::from_slice(payload).map_err(|_| bad())?;
    let link = v
        .get_mut("link")
        .and_then(Value::as_object_mut)
        .ok_or_else(bad)?;
    if let Some(n) = link.get("to").and_then(Value::as_u64) {
        link.insert("to".into(), Value::String(crate::ids::display(n)));
    }
    serde_json::to_vec(&v).map_err(|_| bad())
}

/// The `LinkAdded` upcaster (see [`upcast_link`]).
pub fn upcast_link_added_v1(payload: &[u8]) -> Result<Vec<u8>, trail::TrailError> {
    upcast_link(kinds::LINK_ADDED, payload)
}

/// The `LinkRemoved` upcaster.
pub fn upcast_link_removed_v1(payload: &[u8]) -> Result<Vec<u8>, trail::TrailError> {
    upcast_link(kinds::LINK_REMOVED, payload)
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The link type that attaches a blob to an item (tickets-spec §6).
pub const ATTACHMENT: &str = "attachment";

/// True when `next` is the other half of one write that `prev` began on the
/// same item in the same batch: a status patch then the close it goes with,
/// or a reopen then the status it lands on (FT-1063). The pair is one
/// version, not two.
pub fn rides_with(prev: &Event, next: &Event) -> bool {
    matches!(
        (prev, next),
        (Event::Patched { .. }, Event::Closed { .. })
            | (Event::Reopened { .. }, Event::Patched { .. })
    )
}

/// The item whose history a link record lands in: its source. A link record
/// sits on its own stream, but the fold still lists it there, so it parts the
/// two halves [`rides_with`] would otherwise join.
pub(crate) fn link_source(ev: &Event) -> Option<u64> {
    match ev {
        Event::LinkAdded { link } | Event::LinkRemoved { link } => {
            id_of_ref(&Ref::parse(link.from.as_deref()?).ok()?)
        }
        _ => None,
    }
}

/// Stream number spaces, so an item's version counts only its own events.
pub const CLAIM_BASE: u64 = 1 << 60;
pub const COMMENT_BASE: u64 = 2 << 60;
pub const JOURNAL_BASE: u64 = 3 << 60;
/// The device-action records (`DA-n`), one stream each.
pub const DEVICE_BASE: u64 = 4 << 60;
/// The blob records, one stream each (numbered in upload order; the number
/// is internal: a blob is named by its hash, `blob:sha256:<hex>`).
pub const BLOB_BASE: u64 = 5 << 60;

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
    /// Write version (FT-1063). 0 is every event written before this field
    /// existed: its versions never change. 1 marks events written with a
    /// status and its close or reopen as one version.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub wv: u8,
}

fn is_zero_u8(n: &u8) -> bool {
    *n == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub enum Event {
    Created {
        kind: String,
        /// the id prefix the item was numbered under (`FT` for `FT-21`)
        prefix: String,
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
    /// A link record `LK-n`. Its own stream, so it bumps neither end's
    /// version. (Records written before links had their own stream sit on the
    /// source item's stream; see `upcast_link_added_v1`.)
    LinkAdded {
        link: LinkBody,
    },
    /// The same record removed. Links are immutable: the removal names the
    /// record, the record is never edited.
    LinkRemoved {
        link: LinkBody,
    },
    Closed {
        resolution: Option<String>,
    },
    Reopened {
        was: Option<String>,
    },
    Voided {},
    /// A void taken back (FT-1003): the item is visible again. Only the owner,
    /// or the agent that voided it within the undo window, may write one.
    Unvoided {},
    /// Tags added and removed in one record. Merge-safe: it commutes with
    /// every other writer's changes except another edit of the same field.
    Tagged {
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// A kind change in place. Fields the new kind lacks were moved into
    /// `extra` by the planner; `set` and `unset` carry the whole result.
    KindChanged {
        from: String,
        to: String,
        set: FieldMap,
        unset: Vec<String>,
        before: FieldMap,
    },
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
    /// A claim given back. `owner` marks the owner ending someone else's
    /// claim without its token (tickets spec §8.2.2): the generation of each
    /// item it held moves on, and the record shows in each item's history.
    ClaimReleased {
        claim: u64,
        #[serde(default, skip_serializing_if = "is_false")]
        owner: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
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
    /// A device action: written before an op runs on a device (`intent`) and
    /// after (`outcome`). The ledger is the log of everything done to a
    /// device (devices.md §5.2).
    DeviceAction {
        no: u64,
        rec: Box<DeviceActionRec>,
    },
    /// A blob record (tickets-spec §6, a ledger event, not an item): the
    /// bytes with this SHA-256 are in the blob store. `first_seen` and `by`
    /// are the record's own stamp. Written once per hash; attaching it is
    /// an `attachment` link to `blob:sha256:<hash>`.
    BlobRecorded {
        no: u64,
        /// 64 lowercase hex digits
        hash: String,
        size: u64,
        /// sniffed from the bytes, never from a file name
        mime: String,
    },
    /// The owner had the file with this SHA-256 forgotten (F-103). The
    /// record's own stamp says who and when. Its bytes are expected to be
    /// gone; its name, links and history stay.
    BlobForgotten {
        /// 64 lowercase hex digits
        hash: String,
    },
}

/// A blob record as the read model keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct BlobState {
    pub no: u64,
    pub hash: String,
    pub size: u64,
    pub mime: String,
    pub seq: u64,
    /// who first sent the bytes and when (`first_seen` is `meta.t`)
    pub meta: Meta,
}

/// What a device-action record says. Secrets are never in it: an R3 op
/// records only `args_hash`, and plugins' text passes the masker before it
/// gets here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceActionRec {
    /// `intent` (before the op runs) or `outcome` (after).
    pub phase: String,
    pub device: String,
    pub action: String,
    pub version: u32,
    /// `R0` ... `R3`, `SH`, `EG4`.
    pub risk: String,
    /// The plan the op came from (`pl-4`).
    pub plan: String,
    /// The arguments as sent; absent for R3 ops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    /// SHA-256 of the canonical arguments.
    pub args_hash: String,
    pub why: String,
    /// The device hold this run held, and its fence (never repeats, even
    /// across a restart).
    pub hold: String,
    pub fence: u64,
    /// For an `outcome`: the number of its `intent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// The refusal or failure code, when `ok` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The state before a write, for undo (left out when large: then
    /// `snapshot_hash` says it existed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_hash: Option<String>,
}

/// How many of the newest device actions the read model keeps whole
/// (FT-1913). Older ones lose their long texts ([`DeviceActionState::trim`]);
/// the ledger holds every record whole, and [`DeviceActionState::full_rec`]
/// reads them back from it.
pub const DEVICE_FULL: u64 = 2_000;

/// What the read model keeps of every device action: a [`DeviceActionRec`]
/// without its long texts (`args`, `why`, `summary`, `snapshot`), which only
/// [`DeviceActionState::full_rec`] gives.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceActionRow {
    pub phase: String,
    pub device: String,
    pub action: String,
    pub version: u32,
    pub risk: String,
    pub plan: String,
    pub args_hash: String,
    pub hold: String,
    pub fence: u64,
    pub intent: Option<u64>,
    pub ok: Option<bool>,
    pub code: Option<String>,
    pub snapshot_hash: Option<String>,
    /// `args.limit_s`, kept so that asking whether a command is past its time
    /// limit needs nothing read back.
    pub limit_s: Option<u64>,
}

/// The long texts of a [`DeviceActionRec`].
#[derive(Clone, Debug, PartialEq)]
struct DeviceTexts {
    args: Option<Value>,
    why: String,
    summary: Option<String>,
    snapshot: Option<Value>,
}

/// A device action as the read model keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceActionState {
    pub no: u64,
    pub seq: u64,
    pub meta: Meta,
    pub rec: DeviceActionRow,
    /// `None` once trimmed.
    texts: Option<Box<DeviceTexts>>,
}

/// The ledger record of a trimmed device action could not be read back. It
/// was read when the read model was folded, so this is a fault of the server,
/// not of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable {
    pub no: u64,
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "internal error: the ledger record of device action {} cannot be read",
            self.no
        )
    }
}

impl std::error::Error for Unreadable {}

static READ_FAULT: OnceLock<String> = OnceLock::new();

/// The first ledger record this process could not read back, in plain words:
/// what `/health` shows until a restart.
pub fn read_fault() -> Option<&'static str> {
    READ_FAULT.get().map(String::as_str)
}

/// Logs a failed read-back and keeps it for `/health`. Only the first is kept
/// and logged: a failing disk would repeat it on every call.
fn note_read_fault(da: u64, seq: u64, why: &str) {
    note_fault(format!(
        "ledger record {seq} (device action DA-{da}) could not be read back from disk: {why}. \
         Check the disk that holds the ledger, then restart the server."
    ));
}

/// Keeps and logs the first thing that could not be read back.
pub(crate) fn note_fault(text: String) {
    if READ_FAULT.set(text.clone()).is_ok() {
        eprintln!("flynnos: {text}");
    }
}

impl DeviceActionState {
    /// As it is folded from the ledger, with its texts.
    pub fn new(no: u64, seq: u64, meta: Meta, rec: &DeviceActionRec) -> DeviceActionState {
        let r = rec.clone();
        DeviceActionState {
            no,
            seq,
            meta,
            rec: DeviceActionRow {
                limit_s: r.args.as_ref().and_then(|a| a["limit_s"].as_u64()),
                phase: r.phase,
                device: r.device,
                action: r.action,
                version: r.version,
                risk: r.risk,
                plan: r.plan,
                args_hash: r.args_hash,
                hold: r.hold,
                fence: r.fence,
                intent: r.intent,
                ok: r.ok,
                code: r.code,
                snapshot_hash: r.snapshot_hash,
            },
            texts: Some(Box::new(DeviceTexts {
                args: r.args,
                why: r.why,
                summary: r.summary,
                snapshot: r.snapshot,
            })),
        }
    }

    /// Let go of the long texts. The ledger still has them.
    fn trim(&mut self) {
        self.texts = None;
    }

    /// Have the long texts been let go of here?
    pub fn trimmed(&self) -> bool {
        self.texts.is_none()
    }

    /// The record as it was written while its texts are still held here;
    /// `None` once it was trimmed.
    pub fn held_rec(&self) -> Option<DeviceActionRec> {
        let r = self.rec.clone();
        let t = (**self.texts.as_ref()?).clone();
        Some(DeviceActionRec {
            phase: r.phase,
            device: r.device,
            action: r.action,
            version: r.version,
            risk: r.risk,
            plan: r.plan,
            args: t.args,
            args_hash: r.args_hash,
            why: t.why,
            hold: r.hold,
            fence: r.fence,
            intent: r.intent,
            ok: r.ok,
            code: r.code,
            summary: t.summary,
            snapshot: t.snapshot,
            snapshot_hash: r.snapshot_hash,
        })
    }

    /// The record as it was written, from `ledger` when it was trimmed here.
    /// `ledger` is the one this read model was folded from. Never a record
    /// with blanks in it: a caller that writes from this must write nothing
    /// on `Err`.
    pub fn full_rec(&self, ledger: &disc::State) -> Result<DeviceActionRec, Unreadable> {
        if let Some(r) = self.held_rec() {
            return Ok(r);
        }
        let lost = Unreadable { no: self.no };
        let bytes = ledger.payload(self.seq, &Sha256Digest).map_err(|e| {
            note_read_fault(self.no, self.seq, &e.to_string());
            lost
        })?;
        match serde_json::from_slice::<Payload>(&bytes) {
            Ok(Payload {
                ev: Event::DeviceAction { no, rec },
                ..
            }) if no == self.no => Ok(*rec),
            _ => {
                note_read_fault(self.no, self.seq, "it is not the record that was written");
                Err(lost)
            }
        }
    }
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
            Event::Unvoided {} => UNVOIDED,
            Event::Tagged { .. } => TAGGED,
            Event::KindChanged { .. } => KIND_CHANGED,
            Event::ClaimAcquired { .. } => CLAIM_ACQUIRED,
            Event::ClaimRenewed { .. } => CLAIM_RENEWED,
            Event::ClaimReleased { .. } => CLAIM_RELEASED,
            Event::Commented { .. } => COMMENTED,
            Event::Journal { .. } => JOURNAL,
            Event::DeviceAction { .. } => DEVICE_ACTION,
            Event::BlobRecorded { .. } => BLOB_RECORDED,
            Event::BlobForgotten { .. } => BLOB_FORGOTTEN,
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
            Event::Voided {} | Event::Unvoided {} => vec!["/voided".into()],
            Event::Tagged { .. } => vec!["/fields/tags".into()],
            Event::KindChanged { set, unset, .. } => std::iter::once("/kind".to_owned())
                .chain(
                    set.keys()
                        .chain(unset.iter())
                        .map(|k| format!("/fields/{k}")),
                )
                .collect(),
            _ => vec![],
        }
    }

    /// Does this change commute with changes by other writers? A stale
    /// version is not a conflict when everything since was merge-safe and
    /// touched nothing the stale write wants (see `plan`).
    pub fn merge_safe(&self) -> bool {
        matches!(self, Event::Tagged { .. } | Event::LinkAdded { .. })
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
            Event::Unvoided {} => "unvoid",
            Event::Tagged { add, .. } if add.is_empty() => "untag",
            Event::Tagged { .. } => "tag",
            Event::KindChanged { .. } => "update",
            Event::ClaimAcquired { .. } => "claim",
            Event::ClaimRenewed { .. } => "renew",
            Event::ClaimReleased { .. } => "release",
            Event::Commented { .. } => "comment",
            Event::Journal { .. } => "journal",
            Event::DeviceAction { .. } => "device",
            Event::BlobRecorded { .. } => "upload",
            Event::BlobForgotten { .. } => "forget",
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

impl ItemState {
    /// When it was voided, if it is now.
    pub fn voided_at(&self) -> Option<i64> {
        let last = self.history.iter().rev();
        let mut voids = last.filter(|h| matches!(h.ev, Event::Voided {}));
        self.voided
            .then(|| voids.next().map_or(self.updated.t, |h| h.meta.t))
    }

    /// What every tool says about a voided item (FT-1061), one wording:
    /// "FT-3 was voided (rc-12): hidden, and no op changes it".
    pub fn voided_text(&self) -> String {
        let rc = self
            .history
            .iter()
            .rev()
            .find(|h| matches!(h.ev, Event::Voided {}))
            .map(|h| format!(" (rc-{})", h.meta.rc))
            .unwrap_or_default();
        format!(
            "{} was voided{rc}: hidden, and no op changes it",
            crate::ids::display(self.id)
        )
    }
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
    /// How it was given back, once it was: the release's ledger seq and
    /// write, whether the owner ended it, and its reason (FT-767).
    pub ended: Option<ClaimEnd>,
}

/// The release of a claim, kept so history can show it with its reason.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimEnd {
    pub seq: u64,
    pub meta: Meta,
    pub owner: bool,
    pub reason: Option<String>,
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
    /// compact text, parsed when read (see [`JournalBlob`])
    pub blob: JournalBlob,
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
    /// target id -> (link type, source id). Derived from `links`: the item
    /// side of the backlinks, kept for the reads that want item ids.
    pub inbound: BTreeMap<u64, BTreeSet<(String, u64)>>,
    /// Every link record `LK-n` and the derived backlink index.
    pub links: LinkIndex,
    pub comments: BTreeMap<u64, Vec<Comment>>,
    pub claims: BTreeMap<u64, ClaimRec>,
    /// item id -> newest claim number holding it
    pub item_claim: BTreeMap<u64, u64>,
    /// item id -> current generation (rises on every acquire)
    pub item_gen: BTreeMap<u64, u32>,
    pub journal: BTreeMap<u64, JournalRec>,
    /// Device actions by number (`DA-n`).
    pub device_actions: BTreeMap<u64, DeviceActionState>,
    pub next_da: u64,
    /// Blob records by hash (64 lowercase hex digits).
    pub blobs: BTreeMap<String, BlobState>,
    /// The next blob record number.
    pub next_blob: u64,
    /// Forgotten file hashes, each with who and when (the first record wins).
    /// A hash may be here that no blob record names; that does nothing but
    /// keep it from being uploaded.
    pub forgotten: BTreeMap<String, Meta>,
    /// prefix code -> the next number to hand out (never lowered)
    pub next_num: BTreeMap<u64, u64>,
    pub next_claim: u64,
    pub next_comment: u64,
    pub next_jn: u64,
    pub last_seq: u64,
    /// True once any ledger entry has been applied. `last_seq` is 0 both for
    /// an empty ledger and for one holding only seq 0.
    pub any_entry: bool,
    /// ledger seqs whose payload could not be read
    pub bad: Vec<u64>,
}

impl View {
    /// Pack the read model after a whole fold (FT-1913). Filling a map key
    /// by key leaves its nodes about half empty, and a list that grew keeps
    /// room to spare. Nothing it holds changes.
    pub fn compact(&mut self) {
        fn pack<K: Ord, V>(m: &mut BTreeMap<K, V>) {
            *m = std::mem::take(m).into_iter().collect();
        }
        pack(&mut self.items);
        pack(&mut self.comments);
        pack(&mut self.claims);
        pack(&mut self.journal);
        pack(&mut self.device_actions);
        for i in self.items.values_mut() {
            i.history.shrink_to_fit();
            i.links.shrink_to_fit();
        }
        self.comments.values_mut().for_each(Vec::shrink_to_fit);
    }

    pub fn live_claim(&self, item: u64, now: i64) -> Option<&ClaimRec> {
        let c = self.claims.get(self.item_claim.get(&item)?)?;
        if c.live(now) && c.items.get(&item) == self.item_gen.get(&item) {
            Some(c)
        } else {
            None
        }
    }

    /// When the file with this hash was forgotten, if it was.
    pub fn forgotten_at(&self, hash: &str) -> Option<i64> {
        self.forgotten.get(hash).map(|m| m.t)
    }

    /// What a write that names a forgotten file is told. The date is UTC:
    /// this crate has no time zone.
    pub(crate) fn forgotten_refusal(&self, hash: &str) -> Option<String> {
        self.forgotten_at(hash).map(|t| {
            format!(
                "blob:sha256:{hash} was forgotten on {} (UTC); it cannot be uploaded or attached again",
                utc_date(t)
            )
        })
    }

    /// Every item under `id`, at any depth, each once and never `id` itself.
    /// It ends on a ledger that holds a parent loop too (FT-1583).
    pub fn descendants(&self, id: u64) -> Vec<u64> {
        let mut seen = BTreeSet::from([id]);
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(x) = stack.pop() {
            if x != id {
                out.push(x);
            }
            for c in self.children.get(&x).into_iter().flatten() {
                if seen.insert(*c) {
                    stack.push(*c);
                }
            }
        }
        out
    }

    /// The next number of `prefix` (1 for a prefix with no items yet).
    pub fn next_number(&self, prefix: &str) -> u64 {
        crate::ids::prefix_code(prefix)
            .and_then(|c| self.next_num.get(&c).copied())
            .unwrap_or(1)
    }

    pub fn is_open(&self, id: u64) -> bool {
        self.items
            .get(&id)
            .is_some_and(|i| i.closed.is_none() && !i.voided)
    }

    /// Open items that still block `id` (a `blocks` link from them to it).
    /// The newest claim of `item`, when it was released with a typed wait on
    /// Flynn. Claim numbers only grow, so a later ask has a larger one.
    pub fn released_for_flynn(&self, item: u64) -> Option<u64> {
        let no = *self.item_claim.get(&item)?;
        let claim = self.claims.get(&no).filter(|c| c.released)?;
        let rc = claim.ended.as_ref()?.meta.rc;
        let wake = self.journal.get(&rc)?.blob.get("wake")?;
        let on = wake.get("on")?;
        (on.as_str() == Some("flynn")).then_some(no)
    }

    /// What a notice of `item` shows of its wait: the newest open question
    /// nobody asked that was put in front of it (its link's number, in the
    /// high half) and the claim released to Flynn (the low half). A JSON
    /// number holds it exactly. The halves rise and fall apart, so marks are
    /// compared and merged with [`WaitMark`], never as one number.
    pub fn wait_no(&self, item: u64) -> u64 {
        let claim = self.released_for_flynn(item).unwrap_or(0);
        let unasked = |from: &flynnos_links::Ref| {
            id_of_ref(from)
                .filter(|q| self.is_open(*q))
                .and_then(|q| self.items.get(&q))
                .filter(|q| q.kind == "question")
                .is_some_and(|q| q.fields.get("status").and_then(Value::as_str) != Some("asked"))
        };
        let link = self
            .backlinks(item)
            .into_iter()
            .filter(|l| l.ty == "blocks" && unasked(&l.from))
            .map(|l| l.no)
            .max()
            .unwrap_or(0);
        (link << 32) | claim
    }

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

/// A [`View::wait_no`] as its two numbers. A question closing takes the link
/// back to 0 while a later claim raises the other, so each is its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaitMark {
    pub link: u64,
    pub claim: u64,
}

impl From<u64> for WaitMark {
    /// A mark stored before there were two is a claim number: link 0.
    fn from(n: u64) -> Self {
        WaitMark {
            link: n >> 32,
            claim: n & u64::from(u32::MAX),
        }
    }
}

impl WaitMark {
    pub fn number(self) -> u64 {
        (self.link << 32) | self.claim
    }

    /// Has a mark seen all that `now` shows?
    pub fn covers(self, now: Self) -> bool {
        self.link >= now.link && self.claim >= now.claim
    }

    /// No more of each than `other`: a mark never covers what is not there.
    pub fn min(self, other: Self) -> Self {
        WaitMark {
            link: self.link.min(other.link),
            claim: self.claim.min(other.claim),
        }
    }

    /// The most of each: what two marks have seen between them.
    pub fn max(self, other: Self) -> Self {
        WaitMark {
            link: self.link.max(other.link),
            claim: self.claim.max(other.claim),
        }
    }
}

/// The kinds whose items are counted and never named: people records and
/// Flynn's marks (RL-53, FT-715).
pub const HIDDEN_KINDS: [&str; 2] = ["person", crate::MARK_KIND];

/// What stands where the text pulled out of a forgotten file was.
pub const FORGOTTEN_TEXT: &str = "(the file was forgotten; its text is not shown)";

/// One place a stored file is used ([`View::blob_uses`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobUse {
    pub item: u64,
    /// The link's number, for a link to the file (an attachment).
    pub link: Option<u64>,
    /// The field that names the hash, as a JSON pointer, for any other use.
    pub field: Option<String>,
    /// The comment's number (`cm-N`), for a comment that names the hash.
    pub comment: Option<u64>,
    /// False once the link was removed or the item voided.
    pub live: bool,
}

/// Every string under `v` that holds `hash`, as JSON pointers.
fn naming(v: &Value, hash: &str, at: &str, out: &mut Vec<String>) {
    match v {
        Value::String(s) if s.to_ascii_lowercase().contains(hash) => out.push(at.to_owned()),
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                naming(x, hash, &format!("{at}/{i}"), out);
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                naming(x, hash, &format!("{at}/{k}"), out);
            }
        }
        _ => {}
    }
}

/// Replace the pulled-out text of every forgotten file in an `extracted`
/// list. The ledger keeps the words; no read of this model gives them out.
fn redact_extracted(extracted: Option<&mut Value>, forgotten: &BTreeMap<String, Meta>) {
    let Some(Value::Array(list)) = extracted else {
        return;
    };
    for e in list {
        let gone = e["blob"]
            .as_str()
            .and_then(|b| b.strip_prefix("blob:sha256:"))
            .is_some_and(|h| forgotten.contains_key(h));
        if gone && let Some(t) = e.get_mut("text") {
            *t = Value::String(FORGOTTEN_TEXT.to_owned());
        }
    }
}

fn redact_event(ev: &mut Event, forgotten: &BTreeMap<String, Meta>) {
    match ev {
        Event::Created { fields, .. } => {
            redact_extracted(fields.get_mut("extracted"), forgotten);
        }
        // `before` too: old versions, diffs and undo are rebuilt from it
        Event::Patched { set, before, .. } | Event::KindChanged { set, before, .. } => {
            redact_extracted(set.get_mut("extracted"), forgotten);
            redact_extracted(before.get_mut("extracted"), forgotten);
        }
        _ => {}
    }
}

/// `YYYY-MM-DD` of a Unix time in milliseconds, UTC.
pub fn utc_date(t_ms: i64) -> String {
    let z = t_ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}-{mo:02}-{d:02}")
}

/// The link end for an internal item id (`FT-7`), if the id is an item's.
pub fn ref_of_id(id: u64) -> Option<Ref> {
    crate::ids::split_id(id).map(|(prefix, num)| Ref::Item { prefix, num })
}

/// The internal item id of a link end, if it is an item.
pub fn id_of_ref(r: &Ref) -> Option<u64> {
    match r {
        Ref::Item { prefix, num } => crate::ids::make_id(prefix, *num),
        _ => None,
    }
}

fn is_lk(id: u64) -> bool {
    crate::ids::split_id(id).is_some_and(|(p, _)| p == flynnos_links::LINK_PREFIX)
}

/// How the read model answers "does this link end exist": an item is there,
/// voided, or never was.
pub struct ViewResolver<'a>(pub &'a View);

impl flynnos_links::Resolve for ViewResolver<'_> {
    fn resolve(&self, r: &Ref) -> flynnos_links::Existence {
        use flynnos_links::Existence::*;
        match id_of_ref(r) {
            Some(id) => match self.0.items.get(&id) {
                Some(i) if i.voided => Voided,
                Some(_) => Exists,
                None => Missing,
            },
            None => match r {
                Ref::Blob(h) if self.0.blobs.contains_key(h) => Exists,
                Ref::Blob(_) => Missing,
                _ => Unverified,
            },
        }
    }
}

impl View {
    /// The live links into item `id`: the derived backlinks, in link order.
    pub fn backlinks(&self, id: u64) -> Vec<&LinkRecord> {
        ref_of_id(id).map_or_else(Vec::new, |r| self.links.backlinks(&r))
    }

    /// The live links out of item `id`, in link order.
    pub fn links_out(&self, id: u64) -> Vec<&LinkRecord> {
        ref_of_id(id).map_or_else(Vec::new, |r| self.links.out_of(&r))
    }

    /// Does this link have an end that was voided or never existed?
    pub fn link_dangles(&self, r: &LinkRecord) -> bool {
        use flynnos_links::{Existence, Resolve};
        let res = ViewResolver(self);
        [&r.from, &r.to]
            .into_iter()
            .any(|e| matches!(res.resolve(e), Existence::Voided | Existence::Missing))
    }

    /// Live links with an end that was voided: each stays stored and is
    /// listed here until someone unlinks it or reopens the item.
    pub fn dangling(&self) -> Vec<flynnos_links::Dangling> {
        self.links.dangling(&ViewResolver(self))
    }

    /// The live `attachment` links out of item `id`, in link order.
    pub fn attachments_of(&self, id: u64) -> Vec<&LinkRecord> {
        self.links_out(id)
            .into_iter()
            .filter(|r| r.ty == ATTACHMENT && matches!(r.to, Ref::Blob(_)))
            .collect()
    }

    /// The live `attachment` links to blob `hash`.
    pub fn blob_attachments(&self, hash: &str) -> Vec<&LinkRecord> {
        self.links
            .backlinks(&Ref::Blob(hash.to_owned()))
            .into_iter()
            .filter(|r| r.ty == ATTACHMENT)
            .collect()
    }

    /// Every place the file with this hash is used: each link to it, live or
    /// removed, and each item field that names the hash in any form (bare
    /// hex as a procedure's manifest has it, `blob:sha256:` as a reading or
    /// an article has it, or inside a longer text), and each comment that
    /// names it.
    pub fn blob_uses(&self, hash: &str) -> Vec<BlobUse> {
        let mut out = Vec::new();
        for r in self.links.records() {
            if !matches!(&r.to, Ref::Blob(h) if h == hash) {
                continue;
            }
            let Some(item) = id_of_ref(&r.from) else {
                continue;
            };
            let voided = self.items.get(&item).is_some_and(|i| i.voided);
            out.push(BlobUse {
                item,
                link: Some(r.no),
                field: None,
                comment: None,
                live: r.removed.is_none() && !voided,
            });
        }
        for it in self.items.values() {
            let mut at = Vec::new();
            for (k, x) in &it.fields {
                naming(x, hash, &format!("/{k}"), &mut at);
            }
            out.extend(at.into_iter().map(|field| BlobUse {
                item: it.id,
                link: None,
                field: Some(field),
                comment: None,
                live: !it.voided,
            }));
        }
        for c in self.comments.values().flatten() {
            if c.body.to_ascii_lowercase().contains(hash) {
                out.push(BlobUse {
                    item: c.item,
                    link: None,
                    field: None,
                    comment: Some(c.no),
                    live: !self.items.get(&c.item).is_some_and(|i| i.voided),
                });
            }
        }
        out
    }

    /// For each stored file something names: every item that does, and
    /// whether that use is live, by the rules of [`View::blob_uses`] but in
    /// one pass over the ledger for all files.
    pub fn blob_users(&self) -> BTreeMap<&str, BTreeSet<(u64, bool)>> {
        let mut out: BTreeMap<&str, BTreeSet<(u64, bool)>> = BTreeMap::new();
        let voided = |id: u64| self.items.get(&id).is_some_and(|i| i.voided);
        for r in self.links.records() {
            if let Ref::Blob(h) = &r.to
                && let Some((hash, _)) = self.blobs.get_key_value(h)
                && let Some(item) = id_of_ref(&r.from)
            {
                let live = r.removed.is_none() && !voided(item);
                out.entry(hash).or_default().insert((item, live));
            }
        }
        for it in self.items.values() {
            let mut used = |h| {
                out.entry(h).or_default().insert((it.id, !it.voided));
            };
            for v in it.fields.values() {
                self.hashes_in(v, &mut used);
            }
        }
        for c in self.comments.values().flatten() {
            let live = !voided(c.item);
            self.hashes_of(&c.body, &mut |h| {
                out.entry(h).or_default().insert((c.item, live));
            });
        }
        out
    }

    /// The stored files that no live link, field or comment uses: not empty
    /// and not forgotten. The one answer to "which files are on nothing".
    /// [`View::never_used_blobs`] is the part of it that waits for a page.
    pub fn unused_blobs(&self) -> Vec<(&str, &BlobState)> {
        let users = self.blob_users();
        self.blobs
            .iter()
            .filter(|(h, b)| b.size > 0 && self.forgotten_at(h).is_none())
            .filter(|(h, _)| {
                users
                    .get(h.as_str())
                    .is_none_or(|u| u.iter().all(|(_, live)| !live))
            })
            .map(|(h, b)| (h.as_str(), b))
            .collect()
    }

    /// The part of [`View::unused_blobs`] that waits for a page: no link,
    /// live or removed, and no current field or comment of any item names it,
    /// voided items included. A file only an older version of a field names
    /// is one of these, so no item's history is read here, except that of the
    /// hidden kinds: their files never wait ([`View::hidden_blobs`]).
    pub fn never_used_blobs(&self) -> Vec<(&str, &BlobState)> {
        let users = self.blob_users();
        let mut out: Vec<(&str, &BlobState)> = self
            .blobs
            .iter()
            .filter(|(h, b)| b.size > 0 && self.forgotten_at(h).is_none())
            .filter(|(h, _)| !users.contains_key(h.as_str()))
            .map(|(h, b)| (h.as_str(), b))
            .collect();
        if !out.is_empty() {
            let hidden = self.hidden_blobs();
            out.retain(|(h, _)| !hidden.contains(h));
        }
        out
    }

    /// Each recorded file `it`'s fields or comments name or named, with when
    /// that ended: the change that replaced the value or the voiding of `it`
    /// ([`i64::MAX`] while it lasts). Links are not looked at. It reads the
    /// item's history, so only the owner's list calls it.
    pub fn blob_ends<'a>(&'a self, it: &'a ItemState) -> BTreeMap<&'a str, i64> {
        let voided = it.voided_at().unwrap_or(i64::MAX);
        let mut out: BTreeMap<&str, i64> = BTreeMap::new();
        let mut end = |h, t: i64| {
            let was = out.entry(h).or_insert(t);
            *was = (*was).max(t.min(voided));
        };
        for h in &it.history {
            if let Event::Patched { before, .. } | Event::KindChanged { before, .. } = &h.ev {
                for v in before.values() {
                    self.hashes_in(v, &mut |x| end(x, h.meta.t.min(voided)));
                }
            }
        }
        for v in it.fields.values() {
            self.hashes_in(v, &mut |x| end(x, voided));
        }
        for c in self.comments.get(&it.id).into_iter().flatten() {
            self.hashes_of(&c.body, &mut |x| end(x, voided));
        }
        out
    }

    /// Each recorded file that any version of `it`'s fields names.
    pub fn blobs_ever_named<'a>(&'a self, it: &ItemState) -> BTreeSet<&'a str> {
        let mut out = BTreeSet::new();
        let mut scan = |fields: &FieldMap| {
            for v in fields.values() {
                self.hashes_in(v, &mut |h| {
                    out.insert(h);
                });
            }
        };
        scan(&it.fields);
        for h in &it.history {
            match &h.ev {
                Event::Created { fields, .. } => scan(fields),
                Event::Patched { set, before, .. } | Event::KindChanged { set, before, .. } => {
                    scan(set);
                    scan(before);
                }
                _ => {}
            }
        }
        out
    }

    /// Every recorded file that an item of a hidden kind uses or once used:
    /// no name, hash or bytes of it are offered to anyone who did not have it.
    pub fn hidden_blobs(&self) -> BTreeSet<&str> {
        let hidden = |id: u64| {
            self.items
                .get(&id)
                .is_some_and(|i| HIDDEN_KINDS.contains(&i.kind.as_str()))
        };
        let mut out: BTreeSet<&str> = BTreeSet::new();
        for r in self.links.records() {
            if let Ref::Blob(h) = &r.to
                && id_of_ref(&r.from).is_some_and(hidden)
                && let Some((hash, _)) = self.blobs.get_key_value(h)
            {
                out.insert(hash);
            }
        }
        for it in self.items.values().filter(|i| hidden(i.id)) {
            out.extend(self.blobs_ever_named(it));
        }
        for c in self.comments.values().flatten().filter(|c| hidden(c.item)) {
            self.hashes_of(&c.body, &mut |h| {
                out.insert(h);
            });
        }
        out
    }

    /// Each recorded file whose hash stands anywhere in `text`.
    fn hashes_of<'a>(&'a self, text: &str, found: &mut impl FnMut(&'a str)) {
        for run in text
            .as_bytes()
            .split(|b| !b.is_ascii_hexdigit())
            .filter(|r| r.len() >= 64)
        {
            for w in run.windows(64) {
                let mut hex = [0u8; 64];
                hex.copy_from_slice(w);
                hex.make_ascii_lowercase();
                if let Ok(h) = std::str::from_utf8(&hex)
                    && let Some((hash, _)) = self.blobs.get_key_value(h)
                {
                    found(hash);
                }
            }
        }
    }

    /// [`View::hashes_of`] every string under `v`.
    fn hashes_in<'a>(&'a self, v: &Value, found: &mut impl FnMut(&'a str)) {
        match v {
            Value::String(s) => self.hashes_of(s, found),
            Value::Array(a) => a.iter().for_each(|x| self.hashes_in(x, found)),
            Value::Object(o) => o.values().for_each(|x| self.hashes_in(x, found)),
            _ => {}
        }
    }

    /// Every recorded blob with no live attachment link, with the time its
    /// cleanup clock started: when its last attachment was removed, or when
    /// it was first uploaded if it was never attached (tickets-spec §6: a
    /// blob unattached for the grace period is removed by cleanup).
    pub fn unattached_blobs(&self) -> Vec<(&BlobState, i64)> {
        let mut since: BTreeMap<&str, i64> = BTreeMap::new();
        let mut live: BTreeSet<&str> = BTreeSet::new();
        for r in self.links.records() {
            let Ref::Blob(h) = &r.to else { continue };
            if r.ty != ATTACHMENT {
                continue;
            }
            match &r.removed {
                None => {
                    live.insert(h.as_str());
                }
                Some(rm) => {
                    let t = since.entry(h.as_str()).or_insert(rm.at);
                    *t = (*t).max(rm.at);
                }
            }
        }
        self.blobs
            .values()
            .filter(|b| !live.contains(b.hash.as_str()))
            .map(|b| {
                let t = since
                    .get(b.hash.as_str())
                    .copied()
                    .unwrap_or(b.meta.t)
                    .max(b.meta.t);
                (b, t)
            })
            .collect()
    }
}

/// Fold one link record in and number it. The number is the `LK-n` of the
/// stream for a record written as its own stream, else the next free one
/// (an old record that sat on its source item's stream).
#[allow(clippy::too_many_arguments)]
fn add_link_record(
    links: &mut LinkIndex,
    next_num: &mut BTreeMap<u64, u64>,
    no: u64,
    from: Ref,
    to: Ref,
    body: &LinkBody,
    m: &Meta,
    seq: u64,
) -> bool {
    let unverified = matches!(to, Ref::Url(_) | Ref::Gh { .. });
    let ok = links.add(LinkRecord {
        no,
        from,
        ty: body.ty.clone(),
        to,
        note: body.note.clone(),
        anchor: body.anchor.clone(),
        meta: body.meta.clone(),
        by: m.agent.clone(),
        session: m.session.clone(),
        at: m.t,
        seq,
        removed: None,
        unverified,
    });
    if ok && let Some(code) = crate::ids::prefix_code(flynnos_links::LINK_PREFIX) {
        let n = next_num.entry(code).or_insert(1);
        *n = (*n).max(no + 1);
    }
    ok
}

fn next_lk(next_num: &BTreeMap<u64, u64>) -> u64 {
    crate::ids::prefix_code(flynnos_links::LINK_PREFIX)
        .and_then(|c| next_num.get(&c).copied())
        .unwrap_or(1)
}

/// Add and remove tags on a field map, as a `Tagged` event does.
pub fn apply_tags(fields: &mut FieldMap, add: &[String], remove: &[String]) {
    let mut tags: Vec<Value> = fields
        .get("tags")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    tags.retain(|t| !t.as_str().is_some_and(|s| remove.iter().any(|r| r == s)));
    for a in add {
        if !tags.iter().any(|t| t.as_str() == Some(a.as_str())) {
            tags.push(Value::String(a.clone()));
        }
    }
    if tags.is_empty() {
        fields.remove("tags");
    } else {
        fields.insert("tags".into(), Value::Array(tags));
    }
}

/// The projection TRAIL folds.
pub struct ItemsProjection;

impl Projection for ItemsProjection {
    type State = View;
    fn empty() -> View {
        View {
            next_claim: 1,
            next_comment: 1,
            next_jn: 1,
            next_da: 1,
            next_blob: 1,
            ..View::default()
        }
    }
    fn apply(v: &mut View, e: &Entry) {
        v.last_seq = e.seq;
        v.any_entry = true;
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
                prefix,
                fields,
                parent,
                links,
            } => {
                // the stream must be the id of this prefix: a ledger that
                // disagrees is not one this version can read
                if crate::ids::split_id(id).map(|(p, _)| p).as_deref() != Some(prefix.as_str()) {
                    v.bad.push(e.seq);
                    return;
                }
                let st = ItemState {
                    id,
                    kind: kind.clone(),
                    fields: fields.clone(),
                    parent: *parent,
                    links: {
                        // an old ledger may repeat a link; the read model holds each once
                        let mut seen: Vec<Link> = Vec::new();
                        for l in links {
                            if !seen.contains(l) {
                                seen.push(l.clone());
                            }
                        }
                        seen
                    },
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
                // links written inline on a Created record (older ledgers)
                // become link records, numbered in ledger order
                if let (Some(from), false) = (ref_of_id(id), links.is_empty()) {
                    for l in links {
                        if let Some(to) = ref_of_id(l.to) {
                            if v.links.find(&from, &l.ty, &to).is_some() {
                                continue;
                            }
                            let no = next_lk(&v.next_num);
                            let body = LinkBody {
                                ty: l.ty.clone(),
                                to: to.to_string(),
                                from: None,
                                note: None,
                                anchor: None,
                                meta: None,
                            };
                            add_link_record(
                                &mut v.links,
                                &mut v.next_num,
                                no,
                                from.clone(),
                                to,
                                &body,
                                &m,
                                e.seq,
                            );
                        }
                    }
                }
                let n = v.next_num.entry(crate::ids::code_of(id)).or_insert(1);
                *n = (*n).max(crate::ids::num_of(id) + 1);
                v.items.insert(id, st);
            }
            // a link record on its own stream (`LK-n`): it changes neither
            // end's version, and the backlink side is folded from this same
            // record, never written
            Event::LinkAdded { link } if is_lk(id) => {
                let no = crate::ids::num_of(id);
                let (Some(Ok(from)), Ok(to)) =
                    (link.from.as_deref().map(Ref::parse), Ref::parse(&link.to))
                else {
                    v.bad.push(e.seq);
                    return;
                };
                let Some(fid) = id_of_ref(&from).filter(|f| v.items.contains_key(f)) else {
                    v.bad.push(e.seq);
                    return;
                };
                if !add_link_record(
                    &mut v.links,
                    &mut v.next_num,
                    no,
                    from,
                    to.clone(),
                    link,
                    &m,
                    e.seq,
                ) {
                    v.bad.push(e.seq);
                    return;
                }
                if let Some(tid) = id_of_ref(&to) {
                    v.inbound
                        .entry(tid)
                        .or_default()
                        .insert((link.ty.clone(), fid));
                    if let Some(it) = v.items.get_mut(&fid) {
                        it.links.push(Link {
                            ty: link.ty.clone(),
                            to: tid,
                        });
                    }
                }
                if let Some(it) = v.items.get_mut(&fid) {
                    let version = it.version;
                    it.history.push(HistEntry {
                        version,
                        seq: e.seq,
                        meta: m,
                        ev,
                    });
                }
            }
            Event::LinkRemoved { link } if is_lk(id) => {
                let no = crate::ids::num_of(id);
                let Some(rec) = v.links.get(no).filter(|r| r.live()).cloned() else {
                    v.bad.push(e.seq);
                    return;
                };
                v.links.remove(
                    no,
                    Removal {
                        by: m.agent.clone(),
                        at: m.t,
                        seq: e.seq,
                    },
                );
                let fid = id_of_ref(&rec.from);
                if let Some(tid) = id_of_ref(&rec.to) {
                    if let (Some(s), Some(fid)) = (v.inbound.get_mut(&tid), fid) {
                        s.remove(&(rec.ty.clone(), fid));
                    }
                    if let Some(it) = fid.and_then(|f| v.items.get_mut(&f)) {
                        it.links.retain(|l| !(l.ty == rec.ty && l.to == tid));
                    }
                }
                let _ = link;
                if let Some(it) = fid.and_then(|f| v.items.get_mut(&f)) {
                    let version = it.version;
                    it.history.push(HistEntry {
                        version,
                        seq: e.seq,
                        meta: m,
                        ev,
                    });
                }
            }
            Event::Patched { .. }
            | Event::Moved { .. }
            | Event::LinkAdded { .. }
            | Event::LinkRemoved { .. }
            | Event::Closed { .. }
            | Event::Reopened { .. }
            | Event::Voided {}
            | Event::Unvoided {}
            | Event::Tagged { .. }
            | Event::KindChanged { .. } => {
                let Some(it) = v.items.get_mut(&id) else {
                    v.bad.push(e.seq);
                    return;
                };
                // FT-1063: the status a close or reopen moves with it is part
                // of that one write: the item's version moves once
                let rides = m.wv >= 1
                    && it
                        .history
                        .last()
                        .is_some_and(|h| h.meta.rc == m.rc && rides_with(&h.ev, &ev));
                if !rides {
                    it.version += 1;
                }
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
                    Event::KindChanged { to, set, unset, .. } => {
                        it.kind = to.clone();
                        for (k, x) in set {
                            it.fields.insert(k.clone(), x.clone());
                        }
                        for k in unset {
                            it.fields.remove(k);
                        }
                    }
                    Event::Tagged { add, remove } => apply_tags(&mut it.fields, add, remove),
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
                    // an old link: it sat on the source item's stream and
                    // counted as one of its versions. It still does, on
                    // replay; it also becomes a link record.
                    Event::LinkAdded { link } => {
                        let (Some(from), Ok(to)) = (ref_of_id(id), Ref::parse(&link.to)) else {
                            v.bad.push(e.seq);
                            return;
                        };
                        let mut return_dup = false;
                        // a repeat of a link that is already live adds nothing
                        if v.links.find(&from, &link.ty, &to).is_some() {
                            return_dup = true;
                        }
                        if return_dup {
                            // keep the version bump and history below
                        } else if let Some(tid) = id_of_ref(&to) {
                            it.links.push(Link {
                                ty: link.ty.clone(),
                                to: tid,
                            });
                            v.inbound
                                .entry(tid)
                                .or_default()
                                .insert((link.ty.clone(), id));
                        }
                        if !return_dup {
                            let no = next_lk(&v.next_num);
                            add_link_record(
                                &mut v.links,
                                &mut v.next_num,
                                no,
                                from,
                                to,
                                link,
                                &m,
                                e.seq,
                            );
                        }
                    }
                    Event::LinkRemoved { link } => {
                        if let (Some(from), Ok(to)) = (ref_of_id(id), Ref::parse(&link.to)) {
                            if let Some(tid) = id_of_ref(&to) {
                                it.links.retain(|l| !(l.ty == link.ty && l.to == tid));
                                if let Some(s) = v.inbound.get_mut(&tid) {
                                    s.remove(&(link.ty.clone(), id));
                                }
                            }
                            while let Some(no) = v.links.find(&from, &link.ty, &to).map(|r| r.no) {
                                v.links.remove(
                                    no,
                                    Removal {
                                        by: m.agent.clone(),
                                        at: m.t,
                                        seq: e.seq,
                                    },
                                );
                            }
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
                    Event::Unvoided {} => it.voided = false,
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
                        ended: None,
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
            Event::ClaimReleased {
                claim,
                owner,
                reason,
            } => {
                let Some(c) = v.claims.get_mut(claim) else {
                    v.bad.push(e.seq);
                    return;
                };
                c.released = true;
                c.ended = Some(ClaimEnd {
                    seq: e.seq,
                    meta: m.clone(),
                    owner: *owner,
                    reason: reason.clone(),
                });
                if *owner {
                    // the owner ended it: every item it still held moves to
                    // a new generation, so the holder's next write with
                    // this claim is stale_generation, and the release shows
                    // in each item's history (without a version of its own)
                    let held: Vec<(u64, u32)> = c.items.iter().map(|(i, g)| (*i, *g)).collect();
                    for (item, g) in held {
                        if v.item_gen.get(&item) == Some(&g) {
                            v.item_gen.insert(item, g + 1);
                        }
                        if let Some(it) = v.items.get_mut(&item) {
                            it.history.push(HistEntry {
                                version: it.version,
                                seq: e.seq,
                                meta: m.clone(),
                                ev: ev.clone(),
                            });
                        }
                    }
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
                        blob: JournalBlob::new(blob),
                        touched: touched.iter().copied().collect(),
                        first_seq: *first_seq,
                        count: *count,
                    },
                );
                v.next_jn = v.next_jn.max(no + 1);
            }
            Event::DeviceAction { no, rec } => {
                v.device_actions
                    .insert(*no, DeviceActionState::new(*no, e.seq, m, rec));
                // numbers are handed out one by one, so each new action
                // pushes one out of the whole ones
                if let Some(old) = no
                    .checked_sub(DEVICE_FULL)
                    .and_then(|n| v.device_actions.get_mut(&n))
                {
                    old.trim();
                }
                v.next_da = v.next_da.max(no + 1);
            }
            Event::BlobRecorded {
                no,
                hash,
                size,
                mime,
            } => {
                // one record per hash: a repeat (two writers racing past the
                // check) keeps the first, so first_seen never moves
                v.blobs.entry(hash.clone()).or_insert_with(|| BlobState {
                    no: *no,
                    hash: hash.clone(),
                    size: *size,
                    mime: mime.clone(),
                    seq: e.seq,
                    meta: m,
                });
                v.next_blob = v.next_blob.max(no + 1);
            }
            // the first record wins, so the date never moves; a hash no blob
            // record names is kept too, and only refuses its upload
            Event::BlobForgotten { hash } => {
                v.forgotten.entry(hash.clone()).or_insert(m);
                for it in v.items.values_mut() {
                    redact_extracted(it.fields.get_mut("extracted"), &v.forgotten);
                    for h in &mut it.history {
                        redact_event(&mut h.ev, &v.forgotten);
                    }
                }
            }
        }
        // a later write cannot bring a forgotten file's text back into view
        if !v.forgotten.is_empty()
            && let Some(it) = v.items.get_mut(&id)
        {
            redact_extracted(it.fields.get_mut("extracted"), &v.forgotten);
            if let Some(h) = it.history.last_mut() {
                redact_event(&mut h.ev, &v.forgotten);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_forget_record_folds_once_and_keeps_its_first_date() {
        let mut v = ItemsProjection::empty();
        let hash = "ab".repeat(32);
        // 2026-12-23 23:30 UTC, then a day later
        for (seq, t) in [(0, 1_798_068_600_000_i64), (1, 1_798_155_000_000)] {
            let payload = json!({"m": {"rc": 1, "t": t, "agent": "owner", "session": "s"},
                "e": "blob_forgotten", "hash": hash});
            ItemsProjection::apply(
                &mut v,
                &Entry {
                    seq,
                    stream: BLOB_BASE + 1,
                    kind: kinds::BLOB_FORGOTTEN,
                    sv: 1,
                    payload: serde_json::to_vec(&payload).unwrap(),
                },
            );
        }
        assert!(v.bad.is_empty());
        assert_eq!(v.forgotten_at(&hash), Some(1_798_068_600_000));
        assert_eq!(v.forgotten_at(&"cd".repeat(32)), None);
        assert_eq!(utc_date(1_798_068_600_000), "2026-12-23");
        assert_eq!(utc_date(951_782_400_000), "2000-02-29");
    }
    use trail::Projection;

    fn entry(seq: u64, stream: u64, payload: Value) -> Entry {
        Entry {
            seq,
            kind: kinds::CREATED,
            sv: 2,
            stream,
            payload: serde_json::to_vec(&payload).unwrap(),
        }
    }

    fn created(prefix: &str) -> Value {
        json!({"m":{"rc":1,"t":0,"agent":"a","session":"s"},"e":"created","kind":"task","prefix":prefix,"fields":{},"parent":null,"links":[]})
    }

    #[test]
    fn the_projection_counts_per_prefix_and_never_lowers() {
        let mut v = ItemsProjection::empty();
        let id = |p: &str, n: u64| crate::ids::make_id(p, n).unwrap();
        ItemsProjection::apply(&mut v, &entry(0, id("FT", 1), created("FT")));
        ItemsProjection::apply(&mut v, &entry(1, id("AS", 1), created("AS")));
        // a gap (FT-5 with no FT-2..4) still raises the next number past it
        ItemsProjection::apply(&mut v, &entry(2, id("FT", 5), created("FT")));
        assert_eq!(
            (
                v.next_number("FT"),
                v.next_number("AS"),
                v.next_number("PL")
            ),
            (6, 2, 1)
        );
        assert!(v.bad.is_empty());
    }

    #[test]
    fn a_stream_that_is_not_its_prefixs_id_is_unreadable() {
        let mut v = ItemsProjection::empty();
        // an AS item on an FT stream, and a stream that is no item at all
        ItemsProjection::apply(&mut v, &entry(0, 3, created("AS")));
        ItemsProjection::apply(&mut v, &entry(1, CLAIM_BASE + 1, created("FT")));
        assert_eq!(v.bad, [0, 1]);
        assert!(v.items.is_empty());
    }

    #[test]
    fn only_tags_and_link_adds_commute() {
        let safe = [
            Event::Tagged {
                add: vec![],
                remove: vec![],
            },
            Event::LinkAdded {
                link: LinkBody {
                    ty: "x".into(),
                    to: "FT-1".into(),
                    from: None,
                    note: None,
                    anchor: None,
                    meta: None,
                },
            },
        ];
        assert!(safe.iter().all(Event::merge_safe));
        let unsafe_ = [
            Event::Patched {
                set: FieldMap::new(),
                unset: vec![],
                before: FieldMap::new(),
            },
            Event::LinkRemoved {
                link: LinkBody {
                    ty: "x".into(),
                    to: "FT-1".into(),
                    from: None,
                    note: None,
                    anchor: None,
                    meta: None,
                },
            },
            Event::Closed { resolution: None },
            Event::Voided {},
            Event::Moved {
                from: None,
                to: None,
            },
            Event::KindChanged {
                from: "a".into(),
                to: "b".into(),
                set: FieldMap::new(),
                unset: vec![],
                before: FieldMap::new(),
            },
        ];
        assert!(unsafe_.iter().all(|e| !e.merge_safe()));
        assert_eq!(
            Event::Tagged {
                add: vec![],
                remove: vec!["x".into()]
            }
            .name(),
            "untag"
        );
        assert_eq!(
            Event::Tagged {
                add: vec!["x".into()],
                remove: vec![]
            }
            .name(),
            "tag"
        );
    }

    #[test]
    fn a_device_action_is_its_own_record_kind_and_the_view_folds_it() {
        let rec = DeviceActionRec {
            phase: "intent".into(),
            device: "lab".into(),
            action: "fake.config.set".into(),
            version: 1,
            risk: "R1".into(),
            plan: "pl-1".into(),
            args: None,
            args_hash: "00".repeat(32),
            why: "test".into(),
            hold: "dh-lab-3".into(),
            fence: 3,
            intent: None,
            ok: None,
            code: None,
            summary: None,
            snapshot: None,
            snapshot_hash: None,
        };
        let ev = Event::DeviceAction {
            no: 1,
            rec: Box::new(rec),
        };
        assert_eq!(ev.kind_no(), kinds::DEVICE_ACTION);
        assert!(kinds::ALL.contains(&kinds::DEVICE_ACTION));
        assert_eq!(ev.name(), "device");
        let p = Payload {
            m: Meta {
                rc: 1,
                t: 5,
                agent: "a".into(),
                session: "s".into(),
                wv: 0,
            },
            ev,
        };
        // encode, decode, fold
        let back: Payload = serde_json::from_slice(&p.encode()).unwrap();
        assert_eq!(back, p);
        let mut v = ItemsProjection::empty();
        let mut e = entry(1, DEVICE_BASE + 1, json!(null));
        e.kind = kinds::DEVICE_ACTION;
        e.sv = 1;
        e.payload = p.encode();
        ItemsProjection::apply(&mut v, &e);
        assert_eq!(v.device_actions[&1].rec.fence, 3);
        assert_eq!(v.next_da, 2);
        assert!(v.bad.is_empty());
    }
    #[test]
    fn an_old_status_and_close_keep_two_versions_and_a_new_pair_is_one() {
        // FT-1063: events written before the write-version marker keep the
        // versions they always had; only a marked pair moves once
        let fold = |wv: Option<u8>| {
            let m = match wv {
                Some(n) => json!({"rc":2,"t":1,"agent":"a","session":"s","wv":n}),
                None => json!({"rc":2,"t":1,"agent":"a","session":"s"}),
            };
            let mut v = ItemsProjection::empty();
            let id = crate::ids::make_id("FT", 1).unwrap();
            ItemsProjection::apply(&mut v, &entry(0, id, created("FT")));
            let mut p = entry(
                1,
                id,
                json!({"m": m, "e":"patched","set":{"status":"done"},"unset":[],"before":{}}),
            );
            p.kind = kinds::PATCHED;
            ItemsProjection::apply(&mut v, &p);
            let mut c = entry(2, id, json!({"m": m, "e":"closed","resolution":null}));
            c.kind = kinds::CLOSED;
            ItemsProjection::apply(&mut v, &c);
            assert!(v.bad.is_empty());
            v.items[&id].version
        };
        assert_eq!(fold(None), 3, "an old chain folds to the versions it had");
        assert_eq!(fold(Some(0)), 3);
        assert_eq!(fold(Some(1)), 2, "a marked pair moves the version once");
    }
}
