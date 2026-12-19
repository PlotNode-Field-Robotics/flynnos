//! CLU: the FlynnOS kernel's rules layer (kernel spec §3).
//!
//! A rule is data: a stable id (`TK-001`), a revision, the sentence shown in
//! refusals, the smallest fix, a GEM page, a refusal code from a closed set,
//! a mode, a footprint ([`Watch`]) and a pure check. Plugins hand TRON a
//! [`RulePack`]; TRON builds one [`RuleSet`] at start (the kernel's own
//! rules included, [`kernel_pack`]) and judges every batch with
//! [`RuleSet::judge`]: at plan time, and again under the writer lock.
//!
//! - **Only tighten.** A rule can only say no. There is no allow verdict,
//!   no priority, no override: the set is the union of every pack's
//!   denials, kept sorted by id, so registration order changes nothing.
//! - **New breakage only** (F-015 #7). A batch is refused only if it
//!   *creates* a violation: some item breaks a rule after the batch and did
//!   not before it. Records that already broke a rule (older data, a state a
//!   SENTRY right produced) never block unrelated edits.
//! - **Two kinds of check.** [`Check::State`] is an end-state invariant on
//!   one item ("no done epic has an open child"), judged on the state before
//!   and after the batch through a [`Look`]. [`Check::Change`] is judged on
//!   one changed field with the state before the batch (the kernel's
//!   "changing a field the owner set needs a reason", F-015 #5); a change
//!   rule never needs the after state.
//! - **Seeding.** Only items the batch touches (filtered by each rule's
//!   [`Watch`]) and one hop from them ([`Hop`]) are judged. The after state
//!   is built only when some state rule is seeded.
//! - **UNKNOWN = refuse.** A check that panics is caught and counts as a
//!   violation after the batch, with code `internal_error`.
//! - **Rights are not rules.** [`Gate::Rights`] (an owner's SENTRY right,
//!   K-3) judges in report mode: every new violation comes back as a
//!   warning, none as a refusal.
//!
//! No I/O, no clock (the batch time is in the [`Look`]), no writer.
#![forbid(unsafe_code)]

use flynnos_items::model::{ItemState, Meta, View};
use flynnos_items::rec::{Delta, WriteRec, after_delta};
use flynnos_items::schema::{Problem, Warning};
use flynnos_links::LinkTable;
use std::collections::{BTreeMap, BTreeSet};

/// The rules layer's name: the one place it is spelled, for docs and for
/// refusal messages.
pub const NAME: &str = "CLU";

/// An item's internal id.
pub type ItemId = u64;

/// What a principal may do. TRON gives every caller one (kernel spec §2.2);
/// CLU only reads it, through [`Look::role`] and [`Change::role`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Owner,
    Agent,
    Connector,
    /// The owner as a person, writing through a trusted app (the Mac app),
    /// without an owner proof. It is recorded as its own role so the ledger
    /// tells a person's write from an agent's, but it has no owner power:
    /// every check that asks "is this the owner" says no, and every check
    /// that asks "may this role run the op" treats it as an [`Role::Agent`]
    /// ([`Role::gate`]).
    Human,
    /// An agent whose client returned a yes to a form the server put to it
    /// (FT-207): the one write `confirm_words` makes. Built only by TRON's
    /// [`Principal::mcp_form`] for the MCP server's own handler, never from a
    /// request, an op, the Portal or an import. It has no owner power and
    /// every op table treats it as an [`Role::Agent`] ([`Role::gate`]); the
    /// only thing it adds is that RC-015 lets it write the form label.
    FormAgent,
    /// An agent relaying Flynn's yes to a waiting device in a chat
    /// (FT-1075): the one write the `device` tool's `accept` makes. Built only
    /// by TRON's [`Principal::mcp_accept`] for the MCP server's own accept
    /// handler, never from a request, an op, the Portal or an import. It has
    /// no owner power and every op table treats it as an [`Role::Agent`]
    /// ([`Role::gate`]); the only thing it adds is that RC-042 lets it write
    /// the accept's two shapes.
    AcceptAgent,
}

impl Role {
    /// Every role, for an op any caller may run.
    pub const ALL: &'static [Role] = &[Role::Owner, Role::Agent, Role::Connector];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Agent => "agent",
            Role::Connector => "connector",
            Role::Human => "human",
            Role::FormAgent => "agent_form",
            Role::AcceptAgent => "agent_accept",
        }
    }

    /// The role that op and rule tables are written for: a human who is not
    /// the owner may do what an agent may, and nothing more.
    pub fn gate(self) -> Role {
        match self {
            Role::Human | Role::FormAgent | Role::AcceptAgent => Role::Agent,
            other => other,
        }
    }
}

/// The refusal code of a rule: the closed MCP set, so CLU adds no new codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RuleCode {
    IllegalState,
    NotPermitted,
    Cycle,
}

impl RuleCode {
    pub fn as_str(self) -> &'static str {
        match self {
            RuleCode::IllegalState => "illegal_state",
            RuleCode::NotPermitted => "not_permitted",
            RuleCode::Cycle => "cycle",
        }
    }
}

/// The code of a finding whose check panicked.
pub const INTERNAL_ERROR: &str = "internal_error";

/// Whether a rule refuses or only warns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    Enforce,
    /// A warning, never a refusal: how a rule added over real data starts.
    Shadow,
}

/// How a batch is judged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// The normal path: new violations of `Enforce` rules refuse the batch.
    Enforce,
    /// A SENTRY right by the owner (cancel, comment; K-3): report only. Every
    /// new violation is a warning (`rights_override`), none refuses.
    Rights,
}

impl Gate {
    /// The gate for a batch: [`Gate::Rights`] only for a right asked by the
    /// owner. Anyone else's "cancel" is an ordinary close that rules judge
    /// (F-015 #1).
    pub fn for_batch(role: Role, right: bool) -> Gate {
        if right && role == Role::Owner {
            Gate::Rights
        } else {
            Gate::Enforce
        }
    }
}

/// Also re-check, from each seed, the items one hop away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hop {
    None,
    /// The seed's parent, before and after the batch.
    Parent,
    /// The seed's children, before and after.
    Children,
    /// The items the seed links to with this type (`seed --ty--> x`).
    LinkFrom(&'static str),
    /// The items that link to the seed with this type (`x --ty--> seed`).
    LinkTo(&'static str),
}

/// A rule's footprint: what can break it.
///
/// A touched item seeds the rule when its kind (before or after) is in
/// `kinds` (`"*"` = any) and either `fields` is empty (any change), one of
/// `fields` changed, or a link of one of `links` was added or removed.
/// Besides field names, `fields` may name `kind`, `parent`, `closed` and
/// `voided`; `parent` also matches in `links`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watch {
    pub kinds: &'static [&'static str],
    pub fields: &'static [&'static str],
    pub links: &'static [&'static str],
    pub hop: Hop,
}

/// Why an item violates a rule: the field the refusal points at (relative
/// to the op; empty for the op itself) and the other records involved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Witness {
    pub at: String,
    pub others: Vec<ItemId>,
}

impl Witness {
    pub fn at(at: impl Into<String>) -> Self {
        Witness {
            at: at.into(),
            others: Vec::new(),
        }
    }
    pub fn with(at: impl Into<String>, others: Vec<ItemId>) -> Self {
        Witness {
            at: at.into(),
            others,
        }
    }
}

/// One changed field, for a [`Check::Change`] rule.
pub struct Change<'a> {
    /// The state before the batch.
    pub before: &'a View,
    pub item: ItemId,
    /// A field name, a pseudo-field ([`PSEUDO_FIELDS`]), or `links` for the
    /// removal of a link (then `link` names its record).
    pub field: &'a str,
    /// The link record (`LK-n` number) a removal takes away.
    pub link: Option<u64>,
    pub role: Role,
    /// The writer is Flynn on the Portal (role `human` on channel `web`): a
    /// person editing his own words is never asked for a reason (RL-59).
    pub writer_is_flynn: bool,
    /// The reason the op that made the change gave, if any.
    pub reason: Option<&'a str>,
    /// The item's kind when this batch creates it (it is not in `before`).
    pub created_kind: Option<&'a str>,
    /// The value the batch writes into the field (a create or a set); `None`
    /// for an unset, a pseudo-field or a link removal.
    pub value: Option<&'a serde_json::Value>,
}

impl Change<'_> {
    /// Whether the owner set this field's value as it stood before the
    /// batch (for a link removal: whether the owner made the link).
    pub fn set_by_owner(&self) -> bool {
        match (self.field, self.link) {
            ("links", Some(no)) => link_made_by_owner(self.before, no),
            ("links", None) => false,
            _ => set_by_owner(self.before, self.item, self.field),
        }
    }
}

/// A rule's check.
#[derive(Clone, Copy, Debug)]
pub enum Check {
    /// `Some` when the item is in a bad state in the look's current state.
    State(fn(&Look<'_>, ItemId) -> Option<Witness>),
    /// `Some` when this change of one field is not allowed.
    Change(fn(&Change<'_>) -> Option<Witness>),
}

/// One rule.
#[derive(Clone, Debug)]
pub struct Rule {
    /// Stable id: plugin prefix and number (`TK-001`), unique in a set.
    pub id: &'static str,
    /// Bumped whenever `check` changes meaning; feeds the fingerprint.
    pub rev: u16,
    /// The sentence shown in refusals and in the rules list.
    pub says: &'static str,
    /// The smallest change that passes.
    pub fix: &'static str,
    /// The rule's GEM page (F-016 #4).
    pub gem: &'static str,
    pub code: RuleCode,
    pub mode: Mode,
    pub watch: Watch,
    pub check: Check,
}

/// A plugin's rules.
#[derive(Clone, Debug, Default)]
pub struct RulePack {
    pub plugin: &'static str,
    pub rules: Vec<Rule>,
}

/// The kernel's own rules, part of every [`RuleSet`].
///
/// - `KR-001` (F-015 #5, F-021 #3): agents may change anything, as a
///   person would, but a change by anyone but the owner to something the
///   owner set must carry a short reason (`"reason"` on the op), which is
///   recorded with the change: a field, the item's own state (kind, parent,
///   open or closed, voided), or a link the owner made (removing it, which
///   is also how a link is changed; adding a new link needs none). There
///   are no protected fields: with a reason the change goes through.
pub fn kernel_pack() -> RulePack {
    RulePack {
        plugin: "kernel",
        rules: vec![KR_001],
    }
}

/// See [`kernel_pack`].
pub const KR_001: Rule = Rule {
    id: "KR-001",
    rev: 2,
    says: "Changing something the owner set needs a short reason.",
    fix: "add \"reason\": \"why\" to the op; it is recorded with the change",
    gem: "rules/KR-001",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &["*"],
        fields: &[],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(owner_field_needs_reason),
};

fn owner_field_needs_reason(c: &Change<'_>) -> Option<Witness> {
    let blank = c.reason.is_none_or(|r| r.trim().is_empty());
    (c.role != Role::Owner && !c.writer_is_flynn && blank && c.set_by_owner())
        .then(|| Witness::at(c.field))
}

/// The pseudo-fields: an item's own state, which change rules see as
/// fields (`kind`, `parent`, `closed` for close and reopen, `voided`).
pub const PSEUDO_FIELDS: &[&str] = &["kind", "parent", "closed", "voided"];

/// Whether the value of `field` on `item` in `view` was last set by the
/// owner: the newest history entry that set it belongs to a write whose
/// engine record names the role `owner` (or a Portal person, below).
///
/// Fields are found by their history pointer (`/fields/<name>`); the
/// pseudo-fields by theirs (`/kind`, `/parent`, `/closed`, `/voided`).
/// Creating an item sets its `kind`, its `parent`, that it is open (not
/// `closed`) and that it is not `voided`.
///
/// An undo is not the setter of what it puts back: a value it restored
/// (listed in its engine record's `restored`) counts as set by whoever set it
/// before the undone write.
///
/// "The owner" here is Flynn: the role `owner`, or a person signed in on the
/// Portal (see [`written_by_owner`]).
///
/// A stand-in until K-3's per-field provenance labels (`label_of(id, field)
/// == owner`); only TRON writes the engine record, so the role in it is the
/// one TRON gave the writer.
pub fn set_by_owner(view: &View, item: ItemId, field: &str) -> bool {
    use flynnos_items::model::Event;
    let Some(it) = view.items.get(&item) else {
        return false;
    };
    let pseudo = PSEUDO_FIELDS.contains(&field);
    let ptr = if pseudo {
        format!("/{field}")
    } else {
        format!("/fields/{field}")
    };
    let created_sets = matches!(field, "kind" | "parent" | "closed" | "voided");
    let name = flynnos_items::ids::display(item);
    // An undo that put this field back (its engine record lists it under
    // `restored` with the receipt it undid) did not set the value: whoever
    // set it before that receipt did. Look again from there.
    let mut before = u64::MAX;
    loop {
        let Some(h) = it.history.iter().rev().find(|h| {
            h.seq < before
                && (h.ev.changed().contains(&ptr)
                    || (pseudo && created_sets && matches!(h.ev, Event::Created { .. })))
        }) else {
            return false;
        };
        let Some(j) = view.journal.get(&h.meta.rc) else {
            return false;
        };
        let undone = j
            .blob
            .get("restored")
            .and_then(|r| r.as_array())
            .into_iter()
            .flatten()
            .find(|r| {
                r.get(0).and_then(|x| x.as_str()) == Some(name.as_str())
                    && r.get(1).and_then(|x| x.as_str()) == Some(ptr.as_str())
            })
            .and_then(|r| r.get(2))
            .and_then(|x| x.as_u64())
            .and_then(|rc| view.journal.get(&rc));
        match undone {
            Some(u) if u.first_seq < before => before = u.first_seq,
            _ => {
                return written_by_owner(&j.blob);
            }
        }
    }
}

/// Did the write whose engine record is `blob` come from Flynn? The owner
/// role, or a person signed in on the Portal (role `human` on channel `web`,
/// the same pair TRON stamps with the owner's provenance label). A record that
/// names no channel (a write from before the channel was recorded) is not a
/// Portal person's: it is counted as not Flynn's.
pub fn written_by_owner(blob: &serde_json::Value) -> bool {
    let get = |k: &str| blob.get(k).and_then(|x| x.as_str());
    match get("role") {
        Some(r) if r == Role::Owner.as_str() => true,
        Some(r) if r == Role::Human.as_str() => get("channel") == Some("web"),
        _ => false,
    }
}

/// Whether the owner made link record `no` (`LK-n`): the write whose batch
/// holds the record names the role `owner` in its engine record.
///
/// A link an undo made again (its engine record lists it under `restored`
/// as `["link", from, type, to, rc]`) stands for the link the undone write
/// removed, so it was made by whoever made that one.
pub fn link_made_by_owner(view: &View, no: u64) -> bool {
    let mut no = no;
    // each step goes to an older record, so this ends; the bound is a guard
    for _ in 0..1024 {
        let Some(r) = view.links.get(no) else {
            return false;
        };
        let Some(j) = view
            .journal
            .values()
            .rev()
            .take_while(|j| j.first_seq + u64::from(j.count) > r.seq)
            .find(|j| j.first_seq <= r.seq)
        else {
            return false;
        };
        let (from, to) = (r.from.to_string(), r.to.to_string());
        let undone = j
            .blob
            .get("restored")
            .and_then(|x| x.as_array())
            .into_iter()
            .flatten()
            .find(|e| {
                e.get(0).and_then(|x| x.as_str()) == Some("link")
                    && e.get(1).and_then(|x| x.as_str()) == Some(from.as_str())
                    && e.get(2).and_then(|x| x.as_str()) == Some(r.ty.as_str())
                    && e.get(3).and_then(|x| x.as_str()) == Some(to.as_str())
            })
            .and_then(|e| e.get(4))
            .and_then(|x| x.as_u64())
            .and_then(|rc| view.journal.get(&rc));
        let was = undone.and_then(|u| {
            let end = u.first_seq + u64::from(u.count);
            view.links
                .records()
                .find(|x| {
                    x.no < r.no
                        && x.ty == r.ty
                        && x.from == r.from
                        && x.to == r.to
                        && x.removed
                            .as_ref()
                            .is_some_and(|rm| rm.seq >= u.first_seq && rm.seq < end)
                })
                .map(|x| x.no)
        });
        match was {
            Some(older) => no = older,
            None => {
                return written_by_owner(&j.blob);
            }
        }
    }
    false
}

/// The active rules: the union of every pack, sorted by id.
#[derive(Clone, Debug, Default)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

impl RuleSet {
    /// The kernel's rules only.
    pub fn kernel() -> RuleSet {
        let mut s = RuleSet::default();
        s.add(kernel_pack())
            .expect("the kernel pack is well formed");
        s
    }

    /// Add a pack. Refuses, changing nothing: an id that is not
    /// `PREFIX-NNN`, a duplicate id, an empty `says`, `fix` or `gem`, a
    /// change rule that watches links or hops (it sees one field only).
    pub fn add(&mut self, p: RulePack) -> Result<(), String> {
        let mut ids: BTreeSet<&str> = self.rules.iter().map(|r| r.id).collect();
        for r in &p.rules {
            if !valid_id(r.id) {
                return Err(format!(
                    "rule id {:?} is not PREFIX-NNN (one to three capital letters, a dash, three or more digits)",
                    r.id
                ));
            }
            if !ids.insert(r.id) {
                return Err(format!("rule {} is already registered", r.id));
            }
            if r.says.trim().is_empty() || r.fix.trim().is_empty() || r.gem.trim().is_empty() {
                return Err(format!("rule {} needs says, fix and gem", r.id));
            }
            if r.watch.kinds.is_empty() {
                return Err(format!("rule {} watches no kind", r.id));
            }
            if matches!(r.check, Check::Change(_))
                && (!r.watch.links.is_empty() || r.watch.hop != Hop::None)
            {
                return Err(format!(
                    "rule {} judges one field change; it cannot watch links or hop",
                    r.id
                ));
            }
        }
        self.rules.extend(p.rules);
        self.rules.sort_by(|a, b| a.id.cmp(b.id));
        Ok(())
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn get(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The fingerprint stamped into every seal: SHA-256 over the sorted
    /// `(id, rev, mode)` of the set. The empty set stamps zeros.
    pub fn fingerprint(&self) -> [u8; 32] {
        if self.rules.is_empty() {
            return [0; 32];
        }
        // Each entry is length-prefixed, so no id can run into the next
        // field or the next entry.
        let mut keys: Vec<String> = self
            .rules
            .iter()
            .map(|r| {
                let mode = match r.mode {
                    Mode::Enforce => "enforce",
                    Mode::Shadow => "shadow",
                };
                let k = format!("{}:{}:{}:{mode}", r.id.len(), r.id, r.rev);
                format!("{}:{k}", k.len())
            })
            .collect();
        keys.sort();
        let hex = flynnos_items::canon::sha256_hex(keys.concat().as_bytes());
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
        }
        out
    }

    /// The rules list (for the MCP and GEM): one object per rule.
    pub fn describe(&self) -> Vec<RuleInfo> {
        self.rules
            .iter()
            .map(|r| RuleInfo {
                id: r.id,
                rev: r.rev,
                code: r.code.as_str(),
                mode: match r.mode {
                    Mode::Enforce => "enforce",
                    Mode::Shadow => "shadow",
                },
                says: r.says,
                fix: r.fix,
                gem: r.gem,
                kinds: r.watch.kinds,
            })
            .collect()
    }

    /// Judge a batch: seed the rules from what it touches, judge each seed
    /// before and after, and return every finding in a fixed order (rule id,
    /// then item, then field). Pure: the same batch over the same state gives
    /// the same judgement. Errors only if the batch does not fold into the
    /// read model (the caller refuses it).
    pub fn judge(&self, b: &Batch<'_>) -> Result<Judgement, String> {
        let touched = touches(b);
        let mut findings = Vec::new();
        let mut panics = Vec::new();
        // items this batch creates, with their kinds: a later record of the
        // same batch (a close) is judged on the kind it was made with
        let created: BTreeMap<ItemId, &str> = b
            .recs
            .iter()
            .filter_map(|r| match r {
                WriteRec::Create { id, kind, .. } => Some((*id, kind.as_str())),
                _ => None,
            })
            .collect();
        // change rules: each changed field of each record
        for (i, r) in b.recs.iter().enumerate() {
            for (item, field, link, value) in changed_fields(b.before, r) {
                let mut kinds = kinds_of(b.before, item, r);
                let created_kind = created.get(&item).copied();
                kinds.extend(created_kind.map(str::to_owned));
                for rule in &self.rules {
                    let Check::Change(f) = rule.check else {
                        continue;
                    };
                    let w = &rule.watch;
                    if !kind_match(w, &kinds) || !(w.fields.is_empty() || w.fields.contains(&field))
                    {
                        continue;
                    }
                    let c = Change {
                        before: b.before,
                        item,
                        field,
                        link,
                        role: b.role,
                        writer_is_flynn: b.writer_is_flynn,
                        reason: b.steps.get(i).and_then(|s| s.reason.as_deref()),
                        created_kind,
                        value,
                    };
                    let (witness, panicked) = guarded(|| f(&c));
                    if panicked {
                        panics.push(Panic {
                            rule: rule.id,
                            mode: rule.mode,
                            item,
                            when: When::After,
                        });
                    }
                    if witness.is_some() || panicked {
                        findings.push(Finding::new(
                            rule,
                            item,
                            Verdict {
                                before: false,
                                after: true,
                            },
                            witness,
                            panicked,
                            i,
                            b,
                        ));
                    }
                }
            }
        }
        // state rules: seeds, then one hop, then before and after
        let mut seeds: BTreeMap<(usize, ItemId), usize> = BTreeMap::new();
        for (ri, rule) in self.rules.iter().enumerate() {
            if !matches!(rule.check, Check::State(_)) {
                continue;
            }
            for (id, t) in &touched {
                if t.matches(&rule.watch) {
                    let e = seeds.entry((ri, *id)).or_insert(t.step);
                    *e = (*e).max(t.step);
                }
            }
        }
        if !seeds.is_empty() {
            let delta = after_delta(b.before, b.table, b.recs, b.meta)?;
            let after = Src::Delta(b.before, &delta);
            let mut hopped: BTreeMap<(usize, ItemId), usize> = BTreeMap::new();
            for ((ri, id), step) in &seeds {
                for n in hop(self.rules[*ri].watch.hop, Src::View(b.before), after, *id) {
                    if !seeds.contains_key(&(*ri, n)) {
                        let e = hopped.entry((*ri, n)).or_insert(*step);
                        *e = (*e).max(*step);
                    }
                }
            }
            seeds.extend(hopped);
            let before_look = Look::new(b.before, b.before, b.role, b.now)
                .with_agent(&b.meta.agent)
                .with_session(&b.meta.session);
            let after_look = Look {
                cur: after,
                prev: b.before,
                role: b.role,
                now: b.now,
                agent: &b.meta.agent,
                session: &b.meta.session,
            };
            for ((ri, id), step) in seeds {
                let rule = &self.rules[ri];
                let Check::State(f) = rule.check else {
                    continue;
                };
                let (was, panicked_before) = guarded(|| f(&before_look, id));
                let (now, panicked) = guarded(|| f(&after_look, id));
                for (p, when) in [(panicked_before, When::Before), (panicked, When::After)] {
                    if p {
                        panics.push(Panic {
                            rule: rule.id,
                            mode: rule.mode,
                            item: id,
                            when,
                        });
                    }
                }
                let v = Verdict {
                    before: was.is_some(),
                    after: now.is_some() || panicked,
                };
                if v.before || v.after {
                    findings.push(Finding::new(rule, id, v, now, panicked, step, b));
                }
            }
        }
        findings.sort_by(|a, b| (a.rule, a.item, &a.at).cmp(&(b.rule, b.item, &b.at)));
        findings.dedup_by(|a, b| a.rule == b.rule && a.item == b.item && a.at == b.at);
        panics.sort();
        Ok(Judgement { findings, panics })
    }
}

/// One rule as the rules list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleInfo {
    pub id: &'static str,
    pub rev: u16,
    pub code: &'static str,
    pub mode: &'static str,
    pub says: &'static str,
    pub fix: &'static str,
    pub gem: &'static str,
    pub kinds: &'static [&'static str],
}

fn valid_id(id: &str) -> bool {
    let Some((p, n)) = id.split_once('-') else {
        return false;
    };
    (1..=3).contains(&p.len())
        && p.bytes().all(|b| b.is_ascii_uppercase())
        && n.len() >= 3
        && n.bytes().all(|b| b.is_ascii_digit())
}

/// One step of the batch, as the caller sent it: one per write record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// The op's JSON Pointer in the request (`/ops/2`).
    pub at: String,
    /// Where the op keeps its fields (`set` for an update, `fields` for a
    /// create), so a witness field becomes `/ops/2/set/status`.
    pub fields: Option<&'static str>,
    /// The reason the op gave.
    pub reason: Option<String>,
}

/// A batch to judge.
pub struct Batch<'a> {
    /// The live state before the batch.
    pub before: &'a View,
    /// The batch's resolved write records, in order.
    pub recs: &'a [WriteRec],
    /// One per record (missing steps point at the request root).
    pub steps: &'a [Step],
    pub role: Role,
    /// The writer is Flynn on the Portal (role `human` on channel `web`).
    pub writer_is_flynn: bool,
    /// The batch time.
    pub now: i64,
    pub table: &'a LinkTable,
    /// Stamped on the folded events of the after state.
    pub meta: &'a Meta,
}

/// Is one rule violated on one item, before and after the batch?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub before: bool,
    pub after: bool,
}

impl Verdict {
    /// The batch creates this violation.
    pub fn is_new(self) -> bool {
        self.after && !self.before
    }
}

/// One rule judged on one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub rule: &'static str,
    pub mode: Mode,
    /// The rule's code, or `internal_error` when its check panicked.
    pub code: &'static str,
    pub item: ItemId,
    pub verdict: Verdict,
    pub witness: Option<Witness>,
    pub panicked: bool,
    /// The pointer of the last step that touched the item.
    pub at: String,
    /// `FT-3: An epic can't be done while a child is still open (FT-14).`
    /// The rule's id and GEM page are not in the text: they are `rule` and
    /// `gem`, so the message reads as plain words.
    pub message: String,
    /// The rule's fix, in plain words.
    pub fix: String,
    /// The rule's GEM page (`rules/TK-001`).
    pub gem: &'static str,
}

impl Finding {
    fn new(
        rule: &Rule,
        item: ItemId,
        verdict: Verdict,
        witness: Option<Witness>,
        panicked: bool,
        step: usize,
        b: &Batch<'_>,
    ) -> Finding {
        // a field rule on an item this batch creates points at its create
        // when the last step to touch it is a link: FT-1013
        let made_at = b
            .recs
            .iter()
            .position(|r| matches!(r, WriteRec::Create { id, .. } if *id == item));
        let by_link = matches!(b.recs.get(step), Some(WriteRec::Link { .. }));
        let step = match (by_link, made_at, &witness) {
            (true, Some(k), Some(w)) if !w.at.is_empty() => k,
            _ => step,
        };
        let st = b.steps.get(step);
        // a create has fields, not set: the fix says so (FT-1013)
        let on_create = matches!(b.recs.get(step), Some(WriteRec::Create { .. }));
        let base = st.map(|s| s.at.clone()).unwrap_or_default();
        let at = match (&witness, st.and_then(|s| s.fields)) {
            (Some(w), Some(k)) if !w.at.is_empty() => format!("{base}/{k}/{}", w.at),
            _ => base,
        };
        let says = rule.says.trim_end_matches('.');
        let others = witness
            .as_ref()
            .filter(|w| !w.others.is_empty())
            .map(|w| {
                let ids: Vec<String> = w
                    .others
                    .iter()
                    .map(|o| flynnos_items::ids::display(*o))
                    .collect();
                format!(" ({})", ids.join(", "))
            })
            .unwrap_or_default();
        // FT-586: an item the batch creates has no id yet (the number is
        // only a guess another writer may take): name its create op instead
        let name = if b.before.items.contains_key(&item) {
            flynnos_items::ids::display(item)
        } else {
            b.recs
                .iter()
                .enumerate()
                .find_map(|(k, r)| match r {
                    WriteRec::Create { id, kind, .. } if *id == item => {
                        let at = b.steps.get(k).map(|s| s.at.as_str()).unwrap_or("");
                        Some(format!("the new {kind} at {at}"))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| flynnos_items::ids::display(item))
        };
        let message = if panicked {
            format!("{name}: the rule could not be judged (its check failed); refused to be safe.")
        } else {
            format!("{name}: {says}{others}.")
        };
        Finding {
            rule: rule.id,
            mode: rule.mode,
            code: if panicked {
                INTERNAL_ERROR
            } else {
                rule.code.as_str()
            },
            item,
            verdict,
            witness,
            panicked,
            at,
            message,
            fix: if on_create {
                rule.fix
                    .replace("in the same set", "in the same fields")
                    .replace("\"set\":{", "\"fields\":{")
            } else {
                rule.fix.to_owned()
            },
            gem: rule.gem,
        }
    }
}

/// What [`RuleSet::judge`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Judgement {
    /// Every seed that breaks a rule before or after the batch, sorted.
    pub findings: Vec<Finding>,
    /// Every check that panicked, for the operational log (F-015 #8): a
    /// panic after the batch also refuses (Enforce) or warns (Shadow); one
    /// on the state before it (an old record) changes no verdict but is a
    /// rule bug all the same.
    pub panics: Vec<Panic>,
}

/// When a check ran: on the state before the batch or after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum When {
    Before,
    After,
}

/// A check that panicked.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Panic {
    pub rule: &'static str,
    pub mode: Mode,
    pub item: ItemId,
    pub when: When,
}

impl Panic {
    /// One log line.
    pub fn log_line(&self) -> String {
        format!(
            "{NAME}: rule {} ({}) panicked judging {} {} the batch{}",
            self.rule,
            match self.mode {
                Mode::Enforce => "enforce",
                Mode::Shadow => "shadow",
            },
            flynnos_items::ids::display(self.item),
            match self.when {
                When::Before => "before",
                When::After => "after",
            },
            match (self.when, self.mode) {
                (When::Before, _) => " (an old record; no verdict changed)",
                (When::After, Mode::Shadow) => " (shadow: warned, not refused)",
                (When::After, Mode::Enforce) => " (refused: internal_error)",
            }
        )
    }
}

impl Judgement {
    /// The violations that refuse the batch: new, by `Enforce` rules, on the
    /// normal gate. Never any on [`Gate::Rights`].
    pub fn refusals(&self, gate: Gate) -> Vec<&Finding> {
        if gate == Gate::Rights {
            return Vec::new();
        }
        self.findings
            .iter()
            .filter(|f| f.mode == Mode::Enforce && f.verdict.is_new())
            .collect()
    }

    /// New violations that only warn: by `Shadow` rules, and on
    /// [`Gate::Rights`] every new violation (`rights_override`).
    pub fn warned(&self, gate: Gate) -> Vec<&Finding> {
        self.findings
            .iter()
            .filter(|f| f.verdict.is_new() && (gate == Gate::Rights || f.mode == Mode::Shadow))
            .collect()
    }

    /// The verdicts of the `Enforce` findings, for the kernel's decision.
    pub fn verdicts(&self) -> Vec<Verdict> {
        self.findings
            .iter()
            .filter(|f| f.mode == Mode::Enforce)
            .map(|f| f.verdict)
            .collect()
    }

    /// The refusals as problems, every one of the batch together.
    pub fn problems(&self, gate: Gate) -> Vec<Problem> {
        self.refusals(gate)
            .into_iter()
            .map(|f| {
                let mut p = Problem::new(f.at.clone(), f.code, f.message.clone());
                p.fix = Some(f.fix.clone().into());
                p.rule = Some(f.rule.into());
                p.gem = Some(f.gem.into());
                p
            })
            .collect()
    }

    /// The warnings: `shadow_rule` for a Shadow rule, `rights_override` for
    /// a rule a right went past.
    pub fn warnings(&self, gate: Gate) -> Vec<Warning> {
        self.warned(gate)
            .into_iter()
            .map(|f| Warning {
                path: f.at.clone(),
                code: if gate == Gate::Rights {
                    "rights_override"
                } else {
                    "shadow_rule"
                },
                message: f.message.clone(),
                score: None,
                rule: Some(f.rule.to_owned()),
                gem: Some(f.gem.to_owned()),
            })
            .collect()
    }
}

/// Run a check; a panic is caught and reported.
fn guarded<T>(f: impl FnOnce() -> Option<T>) -> (Option<T>, bool) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => (v, false),
        Err(_) => (None, true),
    }
}

/// Where a [`Look`] reads its current state: a whole view, or a view with a
/// batch's [`Delta`] over it.
#[derive(Clone, Copy)]
enum Src<'a> {
    View(&'a View),
    Delta(&'a View, &'a Delta),
}

impl<'a> Src<'a> {
    fn item(self, id: ItemId) -> Option<&'a ItemState> {
        match self {
            Src::View(v) => v.items.get(&id),
            Src::Delta(v, d) => d.items.get(&id).or_else(|| v.items.get(&id)),
        }
    }
    fn children(self, id: ItemId) -> Option<&'a BTreeSet<ItemId>> {
        match self {
            Src::View(v) => v.children.get(&id),
            Src::Delta(v, d) => d.children.get(&id).or_else(|| v.children.get(&id)),
        }
    }
    fn inbound(self, id: ItemId) -> Option<&'a BTreeSet<(String, ItemId)>> {
        match self {
            Src::View(v) => v.inbound.get(&id),
            Src::Delta(v, d) => d.inbound.get(&id).or_else(|| v.inbound.get(&id)),
        }
    }
}

/// A read-only view of one state, with the state before the batch beside it.
pub struct Look<'a> {
    cur: Src<'a>,
    prev: &'a View,
    role: Role,
    now: i64,
    agent: &'a str,
    session: &'a str,
}

/// Where an item stands in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Open,
    Waiting,
    Done,
    Canceled,
}

impl Group {
    pub fn finished(self) -> bool {
        matches!(self, Group::Done | Group::Canceled)
    }
}

/// Close resolutions that mean "canceled", not "done".
pub const CANCELED_RESOLUTIONS: &[&str] = &[
    "wont_do",
    "canceled",
    "cancelled",
    "duplicate",
    "obsolete",
    "invalid",
];

/// The resolution an owner's cancel or an agent's cancel-as-close writes.
pub const CANCEL_RESOLUTION: &str = "wont_do";

/// The group of an item. Until the tickets plugin (WP-4) declares status
/// groups per kind: voided or closed with a [`CANCELED_RESOLUTIONS`]
/// resolution is canceled; any other close, or the status `done`, is done;
/// a status that starts with `waiting` is waiting; the rest is open.
pub fn group_of(it: &ItemState) -> Group {
    if it.voided {
        return Group::Canceled;
    }
    if let Some(c) = &it.closed {
        return match c.resolution.as_deref() {
            Some(r) if CANCELED_RESOLUTIONS.contains(&r) => Group::Canceled,
            _ => Group::Done,
        };
    }
    match it.fields.get("status").and_then(|v| v.as_str()) {
        Some("done") => Group::Done,
        Some(s) if s.starts_with("waiting") => Group::Waiting,
        _ => Group::Open,
    }
}

/// A text field of an item, if it is a string.
pub fn text<'i>(it: &'i ItemState, field: &str) -> Option<&'i str> {
    it.fields.get(field).and_then(|v| v.as_str())
}

/// The id prefix of an item id (`FT` for `FT-3`).
pub fn prefix_of(id: ItemId) -> Option<String> {
    flynnos_items::ids::split_id(id).map(|(p, _)| p)
}

impl<'a> Look<'a> {
    /// A look at `cur`, with `prev` as the state before the batch. To judge
    /// the state before the batch, pass it as both.
    pub fn new(cur: &'a View, prev: &'a View, role: Role, now: i64) -> Self {
        Look {
            cur: Src::View(cur),
            prev,
            role,
            now,
            agent: "",
            session: "",
        }
    }

    /// The same look with the writer's agent name set (empty by default).
    pub fn with_agent(mut self, agent: &'a str) -> Self {
        self.agent = agent;
        self
    }

    /// The same look with the writer's session set (empty by default).
    pub fn with_session(mut self, session: &'a str) -> Self {
        self.session = session;
        self
    }

    /// The session that writes the batch, as TRON stamps it. Empty when the
    /// look was built without one.
    pub fn session(&self) -> &'a str {
        self.session
    }

    /// The agent that writes the batch, as TRON names it (the door's
    /// `--agent`, never a request field). Empty when the look was built
    /// without one.
    pub fn agent(&self) -> &'a str {
        self.agent
    }

    /// A look at the state `delta` leaves over `prev`.
    pub fn after(delta: &'a Delta, prev: &'a View, role: Role, now: i64) -> Self {
        Look {
            cur: Src::Delta(prev, delta),
            prev,
            role,
            now,
            agent: "",
            session: "",
        }
    }

    /// The item as it stands (voided items included; see [`group_of`]).
    pub fn item(&self, id: ItemId) -> Option<&'a ItemState> {
        self.cur.item(id)
    }

    /// The item as it stood before the batch.
    pub fn before(&self, id: ItemId) -> Option<&'a ItemState> {
        self.prev.items.get(&id)
    }

    /// The whole state before the batch (its history and journal: who wrote
    /// what).
    pub fn prev(&self) -> &'a View {
        self.prev
    }

    pub fn parent(&self, id: ItemId) -> Option<&'a ItemState> {
        self.item(id)
            .and_then(|i| i.parent)
            .and_then(|p| self.item(p))
    }

    pub fn children(&self, id: ItemId) -> Vec<&'a ItemState> {
        self.cur
            .children(id)
            .map(|s| s.iter().filter_map(|c| self.cur.item(*c)).collect())
            .unwrap_or_default()
    }

    /// The items `id` links to with `ty`.
    pub fn links_from(&self, id: ItemId, ty: &str) -> Vec<ItemId> {
        links_from(self.cur, id, ty)
    }

    /// The items that link to `id` with `ty`.
    pub fn links_to(&self, id: ItemId, ty: &str) -> Vec<ItemId> {
        links_to(self.cur, id, ty)
    }

    pub fn group(&self, it: &ItemState) -> Group {
        group_of(it)
    }

    /// Who is writing the batch.
    pub fn role(&self) -> Role {
        self.role
    }

    /// The batch time.
    pub fn now(&self) -> i64 {
        self.now
    }

    /// Whether the owner set `field` of `id` as it stood before the batch.
    pub fn set_by_owner(&self, id: ItemId, field: &str) -> bool {
        set_by_owner(self.prev, id, field)
    }

    /// Every item numbered under `prefix` (voided ones included), as it
    /// stands, in id order. For registry rules over a small namespace (a
    /// code must be unique among the categories); ids carry their prefix,
    /// so this reads only that range.
    pub fn items_with_prefix(&self, prefix: &str) -> Vec<&'a ItemState> {
        let (Some(lo), Some(hi)) = (
            flynnos_items::ids::make_id(prefix, 1),
            flynnos_items::ids::make_id(prefix, flynnos_items::ids::MAX_NUM),
        ) else {
            return Vec::new();
        };
        match self.cur {
            Src::View(v) => v.items.range(lo..=hi).map(|(_, i)| i).collect(),
            Src::Delta(v, d) => {
                let mut out: BTreeMap<ItemId, &'a ItemState> =
                    v.items.range(lo..=hi).map(|(k, i)| (*k, i)).collect();
                for (k, i) in d.items.range(lo..=hi) {
                    out.insert(*k, i);
                }
                out.into_values().collect()
            }
        }
    }
}

fn links_from(v: Src<'_>, id: ItemId, ty: &str) -> Vec<ItemId> {
    v.item(id)
        .map(|i| {
            i.links
                .iter()
                .filter(|l| l.ty == ty)
                .map(|l| l.to)
                .collect()
        })
        .unwrap_or_default()
}

fn links_to(v: Src<'_>, id: ItemId, ty: &str) -> Vec<ItemId> {
    v.inbound(id)
        .map(|s| s.iter().filter(|(t, _)| t == ty).map(|(_, f)| *f).collect())
        .unwrap_or_default()
}

fn hop(h: Hop, before: Src<'_>, after: Src<'_>, id: ItemId) -> BTreeSet<ItemId> {
    let mut out = BTreeSet::new();
    for v in [before, after] {
        match h {
            Hop::None => {}
            Hop::Parent => out.extend(v.item(id).and_then(|i| i.parent)),
            Hop::Children => out.extend(v.children(id).into_iter().flatten().copied()),
            Hop::LinkFrom(ty) => out.extend(links_from(v, id, ty)),
            Hop::LinkTo(ty) => out.extend(links_to(v, id, ty)),
        }
    }
    out.remove(&id);
    out
}

/// What a batch did to one item.
#[derive(Default, Debug)]
struct Touch {
    kinds: BTreeSet<String>,
    facets: BTreeSet<String>,
    links: BTreeSet<String>,
    /// the last record that touched it
    step: usize,
}

impl Touch {
    fn matches(&self, w: &Watch) -> bool {
        if !(w.kinds.contains(&"*") || w.kinds.iter().any(|k| self.kinds.contains(*k))) {
            return false;
        }
        w.fields.is_empty()
            || w.fields.iter().any(|f| self.facets.contains(*f))
            || w.links.iter().any(|l| self.links.contains(*l))
    }
}

fn kind_match(w: &Watch, kinds: &BTreeSet<String>) -> bool {
    w.kinds.contains(&"*") || w.kinds.iter().any(|k| kinds.contains(*k))
}

fn kinds_of(before: &View, item: ItemId, r: &WriteRec) -> BTreeSet<String> {
    let mut k = BTreeSet::new();
    if let Some(i) = before.items.get(&item) {
        k.insert(i.kind.clone());
    }
    match r {
        WriteRec::Create { kind, .. } => {
            k.insert(kind.clone());
        }
        WriteRec::KindChange { to, .. } => {
            k.insert(to.clone());
        }
        _ => {}
    }
    k
}

/// What a record changes, for change rules: field names (with the value
/// written, when one is); the fields a create sets; the item's own state as
/// the pseudo-fields `kind`, `parent`, `closed` (a close or a reopen) and
/// `voided`; and `links` for a link removal, with the record it takes away
/// (on the link's source item).
type Changed<'r> = (ItemId, &'r str, Option<u64>, Option<&'r serde_json::Value>);

fn changed_fields<'r>(before: &View, r: &'r WriteRec) -> Vec<Changed<'r>> {
    let valued = |id: ItemId, set: &'r flynnos_items::schema::FieldMap, unset: &'r [String]| {
        set.iter()
            .map(move |(k, v)| (id, k.as_str(), None, Some(v)))
            .chain(unset.iter().map(move |k| (id, k.as_str(), None, None)))
    };
    match r {
        // a create is judged by the kind it is made with (`created_kind`);
        // nothing it sets was set by anyone before
        WriteRec::Create { id, fields, .. } => valued(*id, fields, &[]).collect(),
        WriteRec::Patch { id, set, unset } => valued(*id, set, unset).collect(),
        WriteRec::KindChange { id, set, unset, .. } => std::iter::once((*id, "kind", None, None))
            .chain(valued(*id, set, unset))
            .collect(),
        WriteRec::Tag { id, .. } => vec![(*id, "tags", None, None)],
        WriteRec::Move { id, .. } => vec![(*id, "parent", None, None)],
        WriteRec::Close { id, .. } | WriteRec::Reopen { id } => vec![(*id, "closed", None, None)],
        WriteRec::Void { id } | WriteRec::Unvoid { id } => vec![(*id, "voided", None, None)],
        WriteRec::Unlink { id, ty, to, lk } => {
            let rec = match lk {
                Some(l) => before.links.get(flynnos_items::ids::num_of(*l)),
                None => {
                    let (f, t) = (
                        flynnos_items::model::ref_of_id(*id),
                        flynnos_items::model::ref_of_id(*to),
                    );
                    match (f, t) {
                        (Some(f), Some(t)) => before
                            .links
                            .find(&f, ty, &t)
                            .or_else(|| before.links.find(&t, ty, &f)),
                        _ => None,
                    }
                }
            };
            match rec.filter(|r| r.live()) {
                Some(r) => {
                    let src = flynnos_items::model::id_of_ref(&r.from).unwrap_or(*id);
                    vec![(src, "links", Some(r.no), None)]
                }
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

/// Every item the batch touches, with what changed on it.
fn touches(b: &Batch<'_>) -> BTreeMap<ItemId, Touch> {
    let mut t: BTreeMap<ItemId, Touch> = BTreeMap::new();
    let is_item = |id: ItemId| flynnos_items::ids::split_id(id).is_some();
    let touch = |t: &mut BTreeMap<ItemId, Touch>, id: ItemId, i: usize| {
        let e = t.entry(id).or_default();
        e.step = e.step.max(i);
        if let Some(it) = b.before.items.get(&id) {
            e.kinds.insert(it.kind.clone());
        }
    };
    for (i, r) in b.recs.iter().enumerate() {
        let id = r.stream();
        match r {
            WriteRec::Create {
                id,
                kind,
                fields,
                parent,
                links,
            } => {
                touch(&mut t, *id, i);
                let e = t.get_mut(id).expect("touched");
                e.kinds.insert(kind.clone());
                e.facets.extend(fields.keys().cloned());
                e.facets.insert("kind".into());
                if parent.is_some() {
                    e.facets.insert("parent".into());
                    e.links.insert("parent".into());
                }
                for (ty, _) in links {
                    e.links.insert(ty.clone());
                }
                for (ty, to) in links {
                    touch(&mut t, *to, i);
                    t.get_mut(to).expect("touched").links.insert(ty.clone());
                }
            }
            WriteRec::Patch { set, unset, .. } => {
                touch(&mut t, id, i);
                let e = t.get_mut(&id).expect("touched");
                e.facets.extend(set.keys().cloned());
                e.facets.extend(unset.iter().cloned());
            }
            WriteRec::KindChange { to, set, unset, .. } => {
                touch(&mut t, id, i);
                let e = t.get_mut(&id).expect("touched");
                e.kinds.insert(to.clone());
                e.facets.insert("kind".into());
                e.facets.extend(set.keys().cloned());
                e.facets.extend(unset.iter().cloned());
            }
            WriteRec::Move { .. } => {
                touch(&mut t, id, i);
                let e = t.get_mut(&id).expect("touched");
                e.facets.insert("parent".into());
                e.links.insert("parent".into());
            }
            WriteRec::Close { .. } | WriteRec::Reopen { .. } => {
                touch(&mut t, id, i);
                t.get_mut(&id)
                    .expect("touched")
                    .facets
                    .insert("closed".into());
            }
            WriteRec::Void { .. } | WriteRec::Unvoid { .. } => {
                touch(&mut t, id, i);
                t.get_mut(&id)
                    .expect("touched")
                    .facets
                    .insert("voided".into());
            }
            WriteRec::Tag { .. } => {
                touch(&mut t, id, i);
                t.get_mut(&id)
                    .expect("touched")
                    .facets
                    .insert("tags".into());
            }
            WriteRec::Link {
                from,
                ty,
                to,
                extra,
                ..
            } => {
                touch(&mut t, *from, i);
                t.get_mut(from).expect("touched").links.insert(ty.clone());
                if extra.to_ext.is_none() && is_item(*to) {
                    touch(&mut t, *to, i);
                    t.get_mut(to).expect("touched").links.insert(ty.clone());
                }
            }
            WriteRec::Unlink { id, ty, to, lk } => {
                let mut ends = vec![*id];
                match lk {
                    Some(l) => {
                        if let Some(rec) = b.before.links.get(flynnos_items::ids::num_of(*l)) {
                            ends.extend(flynnos_items::model::id_of_ref(&rec.from));
                            ends.extend(flynnos_items::model::id_of_ref(&rec.to));
                        }
                    }
                    None if is_item(*to) => ends.push(*to),
                    None => {}
                }
                for e in ends {
                    touch(&mut t, e, i);
                    t.get_mut(&e).expect("touched").links.insert(ty.clone());
                }
            }
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_checked() {
        assert!(valid_id("TK-001"));
        assert!(valid_id("K-0001"));
        assert!(!valid_id("tk-001"));
        assert!(!valid_id("TK-01"));
        assert!(!valid_id("TKXX-001"));
        assert!(!valid_id("TK001"));
    }

    #[test]
    fn the_gate_for_rights_is_the_owners_only() {
        assert_eq!(Gate::for_batch(Role::Owner, true), Gate::Rights);
        assert_eq!(Gate::for_batch(Role::Agent, true), Gate::Enforce);
        assert_eq!(Gate::for_batch(Role::Connector, true), Gate::Enforce);
        assert_eq!(Gate::for_batch(Role::Owner, false), Gate::Enforce);
    }

    #[test]
    fn registration_refuses_bad_rules_and_sorts() {
        let mut s = RuleSet::kernel();
        let mut r = KR_001;
        assert!(
            s.add(RulePack {
                plugin: "x",
                rules: vec![r.clone()]
            })
            .is_err()
        );
        r.id = "ZZ-001";
        r.watch.hop = Hop::Parent;
        assert!(
            s.add(RulePack {
                plugin: "x",
                rules: vec![r.clone()]
            })
            .is_err()
        );
        r.watch.hop = Hop::None;
        r.gem = "";
        assert!(
            s.add(RulePack {
                plugin: "x",
                rules: vec![r.clone()]
            })
            .is_err()
        );
        r.gem = "rules/ZZ-001";
        let mut a = r.clone();
        a.id = "AA-001";
        s.add(RulePack {
            plugin: "x",
            rules: vec![r, a],
        })
        .unwrap();
        let ids: Vec<&str> = s.rules().iter().map(|r| r.id).collect();
        assert_eq!(ids, ["AA-001", "KR-001", "ZZ-001"]);
        assert_eq!(s.describe()[1].code, "not_permitted");
        assert_ne!(s.fingerprint(), [0; 32]);
        assert_eq!(RuleSet::default().fingerprint(), [0; 32]);
    }
}

#[cfg(test)]
mod written_by_owner_tests {
    use super::written_by_owner;
    use serde_json::json;

    #[test]
    fn flynn_is_the_owner_role_or_a_person_on_the_portal() {
        // the owner role, on any door
        assert!(written_by_owner(&json!({"role": "owner"})));
        assert!(written_by_owner(
            &json!({"role": "owner", "channel": "cli"})
        ));
        // a person signed in on the Portal
        assert!(written_by_owner(
            &json!({"role": "human", "channel": "web"})
        ));
        // the same role on another door, or with no channel recorded (older
        // writes), is not Flynn's
        assert!(!written_by_owner(
            &json!({"role": "human", "channel": "mcp"})
        ));
        assert!(!written_by_owner(&json!({"role": "human"})));
        // an agent on the web channel is still an agent
        assert!(!written_by_owner(
            &json!({"role": "agent", "channel": "web"})
        ));
        assert!(!written_by_owner(&json!({"role": "connector"})));
        assert!(!written_by_owner(&json!({})));
    }
}
