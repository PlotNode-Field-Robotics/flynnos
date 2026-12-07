//! An in-memory tickets service for tests and demos: it follows the same
//! rules the real engine enforces (spec §4, §8.2, §11.1) closely enough to
//! drive the view: status and group rules, lanes, knock-on previews, version
//! pins, per-field undo. Synthetic data only.

use std::collections::BTreeMap;

use super::backend::{
    BackendError, ClaimRef, Cmp, Op, Overlap, Page, PickItem, PickKind, Plan, Query, Receipt,
    Replanned, Result, SavedView, StateFilter, Term, TicketsBackend,
};
use super::data::{
    Change as Hist, Comment, FieldChange, Group, Holder, Lane, LinkVm, Row, Ticket, Value,
    kind_info, parse_date,
};

const NOW: &str = "2026-12-05T15:50";

/// A stored link.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LinkRec {
    id: String,
    from: String,
    ty: String,
    to: String,
    label: String,
}

#[derive(Clone, Debug)]
struct Change {
    id: String,
    before: Option<Ticket>,
    after: Option<Ticket>,
}

#[derive(Clone, Debug)]
struct Applied {
    changes: Vec<Change>,
    links_added: Vec<LinkRec>,
    links_removed: Vec<LinkRec>,
}

/// The fake service.
pub struct FakeBackend {
    today: String,
    tickets: BTreeMap<String, Ticket>,
    assets: Vec<PickItem>,
    categories: Vec<String>,
    links: Vec<LinkRec>,
    next_ft: u32,
    next_lk: u32,
    next_plan: u32,
    next_rc: u32,
    plans: BTreeMap<String, (Vec<Op>, Plan)>,
    /// Plans that timed out (`plan_expired`).
    expired: Vec<String>,
    /// Idempotency keys already used: key -> (plan, receipt).
    keys: BTreeMap<String, (String, Receipt)>,
    receipts: BTreeMap<String, Applied>,
    /// The status a ticket had before it began waiting on the owner.
    pre_wait: BTreeMap<String, String>,
    saved: Vec<SavedView>,
    next_vw: u32,
    /// Every write per ticket (`history`).
    hist: BTreeMap<String, Vec<Hist>>,
    /// Flynn's seen markers.
    seen: BTreeMap<String, u32>,
    /// Whether this connection is the verified owner (F-025). The sample is
    /// an agent connection, like PORTAL over MCP.
    pub owner: bool,
    /// Rows per `find` page (the real service cuts by bytes).
    pub page_size: usize,
    /// Every call, for tests (`find`, `get`, `plan`, `apply`...).
    pub calls: Vec<String>,
    /// The ops of every applied plan, in order.
    pub applied: Vec<Vec<Op>>,
    /// The viewer's text files: blob -> text (made-up attachments).
    pub view_texts: BTreeMap<String, String>,
    /// Saves the viewer made: (link, from, new blob).
    pub view_saves: Vec<(String, String, String)>,
    /// Files on the made-up Mac for `a` (attach): path -> size in bytes.
    pub files: BTreeMap<String, u64>,
}

struct Seed<'a> {
    id: &'a str,
    kind: &'a str,
    subject: &'a str,
    status: &'a str,
    category: &'a str,
    due: Option<&'a str>,
    priority: &'a str,
}

impl FakeBackend {
    /// An empty service.
    pub fn empty() -> Self {
        FakeBackend {
            today: "2026-12-05".into(),
            tickets: BTreeMap::new(),
            assets: vec![
                PickItem {
                    id: "AS-12".into(),
                    label: "charge controller · garage".into(),
                },
                PickItem {
                    id: "AS-3".into(),
                    label: "pickup truck".into(),
                },
                PickItem {
                    id: "AS-8".into(),
                    label: "generator · shed".into(),
                },
            ],
            categories: [
                "unsorted",
                "home",
                "home.solar",
                "home.power",
                "home.security",
                "home.water",
                "home.yard",
                "home.kitchen",
                "home.shop",
                "vehicles",
                "flynnos",
                "flynnos.outlands",
                "assets",
                "purchase",
            ]
            .map(String::from)
            .to_vec(),
            links: Vec::new(),
            next_ft: 110,
            next_lk: 1,
            next_plan: 1,
            next_rc: 1,
            plans: BTreeMap::new(),
            expired: Vec::new(),
            keys: BTreeMap::new(),
            page_size: 500,
            receipts: BTreeMap::new(),
            pre_wait: BTreeMap::new(),
            saved: Vec::new(),
            next_vw: 1,
            hist: BTreeMap::new(),
            seen: BTreeMap::new(),
            owner: false,
            calls: Vec::new(),
            applied: Vec::new(),
            view_texts: BTreeMap::new(),
            view_saves: Vec::new(),
            files: [
                ("~/Documents/manuals/inverter-manual.pdf", 812_000),
                ("~/Documents/manuals/inverter-wiring.png", 96_000),
                ("~/Documents/notes.md", 2_100),
                ("~/Movies/shed-walkthrough.mov", 48_000_000),
            ]
            .into_iter()
            .map(|(p, n)| (p.to_string(), n))
            .collect(),
        }
    }

    /// The sample data behind the approved mockups (synthetic).
    pub fn sample() -> Self {
        let mut b = FakeBackend::empty();
        let seeds = [
            Seed {
                id: "FT-103",
                kind: "maintenance",
                subject: "Kia oil change",
                status: "todo",
                category: "vehicles",
                due: Some("2026-12-03"),
                priority: "high",
            },
            Seed {
                id: "FT-88",
                kind: "maintenance",
                subject: "Solar charger firmware 1.4",
                status: "doing",
                category: "home.solar",
                due: Some("2026-12-04"),
                priority: "high",
            },
            Seed {
                id: "FT-97",
                kind: "question",
                subject: "Approve: freezer import",
                status: "asked",
                category: "assets",
                due: Some("2026-12-05"),
                priority: "normal",
            },
            Seed {
                id: "FT-91",
                kind: "maintenance",
                subject: "Generator run test",
                status: "scheduled",
                category: "home.power",
                due: Some("2026-12-05"),
                priority: "normal",
            },
            Seed {
                id: "FT-81",
                kind: "task",
                subject: "Gate opener replacement",
                status: "todo",
                category: "home.security",
                due: None,
                priority: "none",
            },
            Seed {
                id: "FT-74",
                kind: "chore",
                subject: "Replace Ring cam battery",
                status: "todo",
                category: "home.security",
                due: Some("2026-12-08"),
                priority: "normal",
            },
            Seed {
                id: "FT-62",
                kind: "maintenance",
                subject: "Water filter swap",
                status: "todo",
                category: "home.water",
                due: Some("2026-12-10"),
                priority: "normal",
            },
            Seed {
                id: "FT-58",
                kind: "purchase",
                subject: "Buy freezer thermometer",
                status: "wanted",
                category: "purchase",
                due: None,
                priority: "low",
            },
            Seed {
                id: "FT-109",
                kind: "idea",
                subject: "Idea: rain gauge on the mesh",
                status: "new",
                category: "flynnos.outlands",
                due: None,
                priority: "none",
            },
            Seed {
                id: "FT-55",
                kind: "chore",
                subject: "Truck registration",
                status: "todo",
                category: "vehicles",
                due: Some("2026-12-14"),
                priority: "normal",
            },
            Seed {
                id: "FT-90",
                kind: "build",
                subject: "Battery bank capacity test",
                status: "todo",
                category: "home.solar",
                due: None,
                priority: "normal",
            },
            Seed {
                id: "FT-77",
                kind: "purchase",
                subject: "LoRa antenna (ordered)",
                status: "ordered",
                category: "purchase",
                due: None,
                priority: "normal",
            },
            Seed {
                id: "FT-99",
                kind: "question",
                subject: "Which LoRa antenna?",
                status: "asked",
                category: "flynnos.outlands",
                due: None,
                priority: "normal",
            },
            Seed {
                id: "FT-86",
                kind: "chore",
                subject: "Fridge filter",
                status: "done",
                category: "home.kitchen",
                due: None,
                priority: "none",
            },
            Seed {
                id: "FT-84",
                kind: "chore",
                subject: "Backup restore test",
                status: "done",
                category: "flynnos",
                due: None,
                priority: "none",
            },
            Seed {
                id: "FT-79",
                kind: "chore",
                subject: "Chicken coop door",
                status: "done",
                category: "home.yard",
                due: None,
                priority: "none",
            },
            Seed {
                id: "FT-80",
                kind: "task",
                subject: "Old gate motor repair",
                status: "canceled",
                category: "home.security",
                due: None,
                priority: "none",
            },
            Seed {
                id: "FT-70",
                kind: "epic",
                subject: "Solar upgrade",
                status: "active",
                category: "home.solar",
                due: None,
                priority: "normal",
            },
        ];
        for s in seeds {
            b.seed(s);
        }
        b.set_field_raw("FT-88", "body", "Update the charge controller to firmware 1.4 for the new lithium profile.\nBack up the current settings first; the update resets absorb voltage.");
        b.fields_mut("FT-88")
            .insert("parts".into(), Value::List(vec!["USB-RS485 cable".into()]));
        b.fields_mut("FT-88").insert(
            "cost".into(),
            Value::Money {
                amount: "18.00".into(),
                currency: "USD".into(),
            },
        );
        b.fields_mut("FT-88")
            .insert("about".into(), Value::Text("AS-12".into()));
        b.set_field_raw("FT-88", "tags", "firmware solar");
        b.set_field_raw("FT-88", "start", "2026-12-01");
        b.set_field_raw("FT-88", "planned", "2026-12-03");
        b.tickets.get_mut("FT-88").unwrap().holder = Some(Holder {
            claim: "cl-3".into(),
            agent: "claude".into(),
            expires_in_s: 720,
        });
        b.tickets.get_mut("FT-88").unwrap().attachments = vec![
            super::data::Attachment {
                blob: "b:1".into(),
                filename: "manual-v1.4.pdf".into(),
                mime: "application/pdf".into(),
                lk: "LK-901".into(),
            },
            super::data::Attachment {
                blob: "b:2".into(),
                filename: "settings-before.jpg".into(),
                mime: "image/jpeg".into(),
                lk: "LK-902".into(),
            },
            super::data::Attachment {
                blob: "b:3".into(),
                filename: "firmware-notes.md".into(),
                mime: "text/plain".into(),
                lk: "LK-903".into(),
            },
        ];
        b.view_texts.insert("b:3".into(), FAKE_NOTES.into());
        b.tickets.get_mut("FT-88").unwrap().comments = vec![
            Comment {
                no: 1,
                by: "claude".into(),
                at: "14:02".into(),
                body: "Downloaded 1.4 and checked the hash. Waiting on the cable.".into(),
            },
            Comment {
                no: 2,
                by: "flynn".into(),
                at: "14:30".into(),
                body: "Cable's in the truck, grab it tomorrow.".into(),
            },
        ];
        b.tickets.get_mut("FT-88").unwrap().history_len = 7;
        b.set_field_raw("FT-97", "choices", "A|B|C");
        b.set_field_raw("FT-99", "choices", "A|B|C");
        b.fields_mut("FT-99")
            .insert("recommendation".into(), Value::Text("B".into()));
        b.tickets.get_mut("FT-97").unwrap().row.waiting_on = Some("owner".into());
        b.tickets.get_mut("FT-77").unwrap().row.waiting_on = Some("delivery".into());
        b.tickets.get_mut("FT-80").unwrap().row.resolution = Some("obsolete".into());
        for (id, at) in [
            ("FT-86", NOW),
            ("FT-84", "2026-12-04T09:00"),
            ("FT-79", "2026-12-02T10:00"),
        ] {
            let t = b.tickets.get_mut(id).unwrap();
            t.row.resolution = Some("done".into());
            t.row.updated = at.into();
        }
        b.tickets.get_mut("FT-80").unwrap().row.updated = "2026-12-03T10:00".into();
        b.fields_mut("FT-77")
            .insert("vendor".into(), Value::Text("Radio Shack".into()));
        b.fields_mut("FT-58").insert("qty".into(), Value::Int(1));
        for (id, asset) in [("FT-103", "AS-3"), ("FT-91", "AS-8"), ("FT-62", "AS-12")] {
            b.fields_mut(id)
                .insert("about".into(), Value::Text(asset.into()));
        }
        b.link("FT-88", "blocks", "FT-90", "battery bank capacity test");
        b.link("FT-88", "about", "AS-12", "charge controller · garage");
        b.link("FT-88", "in_project", "PJ-2", "solar upgrade");
        b.link("FT-70", "parent", "FT-88", "");
        b.link("FT-91", "sparked", "FT-109", "");
        b.refresh_all();
        // Flynn has looked at everything as it stands.
        let ids: Vec<String> = b.tickets.keys().cloned().collect();
        for id in ids {
            b.see(&id);
        }
        b
    }

    fn fields_mut(&mut self, id: &str) -> &mut BTreeMap<String, Value> {
        &mut self.tickets.get_mut(id).unwrap().fields
    }

    fn set_field_raw(&mut self, id: &str, name: &str, v: &str) {
        let t = self.tickets.get_mut(id).unwrap();
        match name {
            "body" => t.body = v.into(),
            "tags" => t.row.tags = v.split_whitespace().map(String::from).collect(),
            "start" => t.start = Some(v.into()),
            "planned" => t.planned = Some(v.into()),
            "choices" => {
                t.fields.insert(
                    name.into(),
                    Value::List(v.split('|').map(String::from).collect()),
                );
            }
            _ => {}
        }
    }

    fn seed(&mut self, s: Seed<'_>) {
        let info = kind_info(s.kind).expect("sample kind");
        let group = info.group_of(s.status).expect("sample status");
        let row = Row {
            id: s.id.into(),
            v: 1,
            kind: s.kind.into(),
            subject: s.subject.into(),
            status: s.status.into(),
            group,
            lane: Lane::Todo,
            category: s.category.into(),
            priority: s.priority.into(),
            tags: Vec::new(),
            due: s.due.map(String::from),
            holder: None,
            overdue: false,
            repeats: false,
            urgency: 0,
            blocked_by: Vec::new(),
            waiting_on: None,
            resolution: None,
            choices: 0,
            recommendation: None,
            sparked_by: None,
            updated: NOW.into(),
            unseen: 0,
        };
        self.tickets.insert(
            s.id.into(),
            Ticket {
                row,
                body: String::new(),
                origin_note: String::new(),
                start: None,
                planned: None,
                fields: BTreeMap::new(),
                holder: None,
                epic: None,
                project: None,
                links: Vec::new(),
                attachments: Vec::new(),
                comments: Vec::new(),
                created: "2026-11-28".into(),
                created_by: "flynn".into(),
                updated_by: "claude".into(),
                history_len: 1,
                seen: 0,
                changes: Vec::new(),
            },
        );
    }

    /// Adds a link between two items (test setup).
    pub fn link(&mut self, from: &str, ty: &str, to: &str, label: &str) -> String {
        let id = format!("LK-{}", self.next_lk);
        self.next_lk += 1;
        self.links.push(LinkRec {
            id: id.clone(),
            from: from.into(),
            ty: ty.into(),
            to: to.into(),
            label: label.into(),
        });
        id
    }

    /// Times out every plan not yet applied (`plan_expired`).
    pub fn expire_plans(&mut self) {
        let ids: Vec<String> = self.plans.keys().cloned().collect();
        self.plans.clear();
        self.expired.extend(ids);
    }

    /// Direct access for tests that play "an agent wrote it".
    pub fn ticket(&self, id: &str) -> Option<&Ticket> {
        self.tickets.get(id)
    }

    /// Changes a ticket the way another writer would (`claude`), bumping its
    /// version (test helper for the clash and since-you-looked flows).
    pub fn poke(&mut self, id: &str, f: impl FnOnce(&mut Ticket)) {
        self.poke_by(id, "claude", None, f);
    }

    /// Like [`FakeBackend::poke`], naming the writer and the reason; the
    /// change lands in the ticket's history.
    pub fn poke_by(
        &mut self,
        id: &str,
        agent: &str,
        reason: Option<&str>,
        f: impl FnOnce(&mut Ticket),
    ) {
        if let Some(t) = self.tickets.get_mut(id) {
            let before = t.clone();
            f(t);
            t.row.v += 1;
            t.history_len += 1;
            t.updated_by = agent.into();
            t.row.updated = NOW.into();
            let comment = t.comments.len() > before.comments.len();
            let rec = Hist {
                version: t.row.v,
                receipt: format!("rc-x{}", t.row.v),
                agent: agent.into(),
                role: "agent".into(),
                op: if comment { "comment" } else { "update" }.into(),
                fields: diff(&before, t),
                reasons: reason.map(String::from).into_iter().collect(),
                mine: false,
                at: Some("14:02".into()),
            };
            self.hist.entry(id.into()).or_default().push(rec);
        }
        self.refresh_all();
    }

    /// Marks a ticket seen at its current version (test setup).
    pub fn see(&mut self, id: &str) {
        if let Some(t) = self.tickets.get(id) {
            self.seen.insert(id.into(), t.row.v);
        }
    }

    fn unseen_count(&self, id: &str) -> u32 {
        let seen = self.seen.get(id).copied().unwrap_or(0);
        self.hist.get(id).map_or(0, |h| {
            h.iter().filter(|c| c.version > seen && !c.mine).count() as u32
        })
    }

    fn decorate(&self, t: &mut Ticket) {
        let seen = self.seen.get(&t.row.id).copied().unwrap_or(0);
        let changes: Vec<Hist> = self
            .hist
            .get(&t.row.id)
            .map(|h| {
                h.iter()
                    .filter(|c| c.version > seen && !c.mine)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        t.seen = seen;
        t.row.unseen = changes.len() as u32;
        t.changes = changes;
    }

    /// Built-ins first (spec 8.5), then the saved ones.
    fn view_list(&self) -> Vec<SavedView> {
        let term = |f: &str, v: &str| Term {
            field: f.into(),
            cmp: Cmp::Eq,
            value: v.into(),
        };
        let builtin = |name: &str, terms: Vec<Term>| SavedView {
            id: name.into(),
            name: name.into(),
            query: Query {
                terms,
                ..Query::default()
            },
            builtin: true,
            shared: true,
            v: 1,
        };
        let mut v = vec![
            builtin("inbox", vec![term("kind", "idea"), term("status", "new")]),
            builtin("ready", vec![term("ready", "true")]),
            builtin("overdue", vec![term("overdue", "true")]),
            builtin("waiting-on-owner", vec![term("waiting_on", "owner")]),
        ];
        v.extend(self.saved.iter().cloned());
        v
    }

    fn open(group: Group) -> bool {
        !group.finished()
    }

    /// Recomputes group, derived links, blocked-by, lane and overdue.
    fn refresh_all(&mut self) {
        let today = parse_date(&self.today);
        let open: BTreeMap<String, bool> = self
            .tickets
            .iter()
            .map(|(k, t)| (k.clone(), Self::open(t.row.group)))
            .collect();
        let links = self.links.clone();
        for t in self.tickets.values_mut() {
            let id = t.row.id.clone();
            let info = kind_info(&t.row.kind).expect("kind");
            t.row.group = info.group_of(&t.row.status).unwrap_or(Group::Todo);
            t.links = links
                .iter()
                .filter(|l| l.from == id || l.to == id)
                .map(|l| LinkVm {
                    id: l.id.clone(),
                    ty: l.ty.clone(),
                    inward: l.to == id,
                    other: if l.from == id {
                        l.to.clone()
                    } else {
                        l.from.clone()
                    },
                    label: l.label.clone(),
                })
                .collect();
            t.row.blocked_by = links
                .iter()
                .filter(|l| l.ty == "blocks" && l.to == id && *open.get(&l.from).unwrap_or(&false))
                .map(|l| l.from.clone())
                .collect();
            t.row.sparked_by = links
                .iter()
                .find(|l| l.ty == "sparked" && l.to == id)
                .map(|l| l.from.clone());
            t.epic = links
                .iter()
                .find(|l| l.ty == "parent" && l.to == id)
                .map(|l| l.from.clone());
            t.project = links
                .iter()
                .find(|l| l.ty == "in_project" && l.from == id)
                .map(|l| l.to.clone());
            t.row.holder = t.holder.as_ref().map(|h| h.agent.clone());
            t.row.choices = match t.fields.get("choices") {
                Some(Value::List(l)) => l.len(),
                _ => 0,
            };
            t.row.recommendation = match t.fields.get("recommendation") {
                Some(Value::Text(s)) if !s.is_empty() => Some(s.clone()),
                _ => None,
            };
            t.row.overdue = !t.row.group.finished()
                && matches!((t.row.due.as_deref().and_then(parse_date), today), (Some(d), Some(n)) if d < n);
            // Lane precedence (spec §11.1): Needs Flynn, Blocked/Waiting,
            // then the group; closed is always Done.
            let waiting_owner = t.row.waiting_on.as_deref() == Some("owner");
            t.row.lane = if t.row.group.finished() {
                Lane::Done
            } else if waiting_owner || (t.row.kind == "question" && t.row.status == "asked") {
                Lane::NeedsFlynn
            } else if !t.row.blocked_by.is_empty() || t.row.group == Group::Waiting {
                Lane::BlockedWaiting
            } else {
                match t.row.group {
                    Group::Backlog => Lane::Ideas,
                    Group::Todo => Lane::Todo,
                    _ => Lane::InProgress,
                }
            };
            let prio = match t.row.priority.as_str() {
                "urgent" => 6,
                "high" => 4,
                "normal" => 2,
                _ => 0,
            };
            t.row.urgency = prio
                + if t.row.overdue { 12 } else { 0 }
                + if t.row.group == Group::Active { 4 } else { 0 }
                - if t.row.kind == "idea" { 3 } else { 0 }
                - if t.row.lane == Lane::BlockedWaiting {
                    5
                } else {
                    0
                };
        }
    }

    fn get_ref(&self, id: &str) -> Result<&Ticket> {
        self.tickets
            .get(id)
            .ok_or_else(|| BackendError::new("not_found", format!("{id} does not exist")))
    }

    fn matches(&self, t: &Ticket, q: &Query) -> bool {
        let open = Self::open(t.row.group);
        match q.state {
            StateFilter::Open if !open => return false,
            StateFilter::Closed if open => return false,
            _ => {}
        }
        if !q.text.is_empty() {
            let needle = q.text.to_lowercase();
            let hay = format!(
                "{} {} {} {}",
                t.row.id,
                t.row.subject,
                t.body,
                t.comments
                    .iter()
                    .map(|c| c.body.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            )
            .to_lowercase();
            if !hay.contains(&needle) {
                return false;
            }
        }
        q.terms.iter().all(|term| {
            let have = field_text(t, &term.field);
            let want = term.value.to_lowercase();
            let have_l = have.to_lowercase();
            match term.cmp {
                Cmp::Eq => have_l == want || have_l.split(" · ").any(|p| p == want),
                Cmp::Not => have_l != want,
                Cmp::Has => have_l.contains(&want),
                Cmp::Lt | Cmp::Gt => {
                    let ord = match (have.parse::<i64>(), want.parse::<i64>()) {
                        (Ok(a), Ok(b)) => Some(a.cmp(&b)),
                        _ => match (parse_date(&have), parse_date(&term.value)) {
                            (Some(a), Some(b)) => Some(a.cmp(&b)),
                            _ => None,
                        },
                    };
                    match (ord, term.cmp) {
                        (Some(o), Cmp::Lt) => o.is_lt(),
                        (Some(o), Cmp::Gt) => o.is_gt(),
                        _ => false,
                    }
                }
            }
        })
    }

    /// Validates and previews ops against a scratch copy; returns the plan
    /// and the changes `apply` will commit.
    fn build(&self, ops: &[Op]) -> Result<(Plan, Applied)> {
        let mut scratch = self.tickets.clone();
        let mut plan = Plan::default();
        let mut applied = Applied {
            changes: Vec::new(),
            links_added: Vec::new(),
            links_removed: Vec::new(),
        };
        let mut next_ft = self.next_ft;
        let mut next_lk = self.next_lk;
        let mut links = self.links.clone();
        for op in ops {
            match op {
                Op::Update {
                    id,
                    version,
                    set,
                    unset,
                    ..
                } => {
                    let cur = scratch
                        .get(id)
                        .ok_or_else(|| BackendError::new("not_found", format!("{id} not found")))?
                        .clone();
                    if cur.row.v != *version {
                        let later: Vec<&Hist> = self
                            .hist
                            .get(id)
                            .map(|h| h.iter().filter(|c| c.version > *version).collect())
                            .unwrap_or_default();
                        let wanted: Vec<&str> = set
                            .iter()
                            .map(|(n, _)| n.as_str())
                            .chain(unset.iter().map(String::as_str))
                            .collect();
                        let mut overlap = Vec::new();
                        let mut others = Vec::new();
                        for c in &later {
                            for f in &c.fields {
                                if wanted.contains(&f.field.as_str()) {
                                    if overlap.iter().any(|o: &Overlap| o.field == f.field) {
                                        continue;
                                    }
                                    overlap.push(Overlap {
                                        field: f.field.clone(),
                                        original: f.from.clone().unwrap_or_default(),
                                        current: cur.show_field(&f.field),
                                        by: c.agent.clone(),
                                        at: c.at.clone().unwrap_or_default(),
                                        reason: c.reasons.first().cloned(),
                                    });
                                } else if !others.contains(&f.field) {
                                    others.push(f.field.clone());
                                }
                            }
                        }
                        // Something changed that the log does not explain
                        // (a kind change, say): refuse as a plain conflict.
                        if later.is_empty() || !overlap.is_empty() {
                            return Err(BackendError::new(
                                "conflict",
                                format!("{id} is at v{}, you edited v{version}", cur.row.v),
                            )
                            .fix("re-read the ticket")
                            .overlap(overlap));
                        }
                        plan.replanned.push(Replanned {
                            id: id.clone(),
                            from: *version,
                            to: cur.row.v,
                            others_changed: others,
                        });
                    }
                    let mut t = cur.clone();
                    for (name, val) in set {
                        self.set_field(&mut t, name, Some(val), &mut plan)?;
                    }
                    for name in unset {
                        self.set_field(&mut t, name, None, &mut plan)?;
                    }
                    self.check_rules(&t)?;
                    if let Some(h) = &cur.holder {
                        plan.ends_claim = Some(h.agent.clone());
                        plan.knock_ons
                            .push(format!("ends {}'s claim on {id}", h.agent));
                    }
                    for name in set.iter().map(|(n, _)| n).chain(unset.iter()) {
                        let (a, b) = (cur.show_field(name), t.show_field(name));
                        if a != b {
                            plan.preview
                                .push(format!("{id} {name}: {} → {}", dash(&a), dash(&b)));
                        }
                    }
                    bump(&mut t);
                    changed(&mut applied, id, &cur, &t);
                    scratch.insert(id.clone(), t);
                }
                Op::Close {
                    id,
                    version,
                    status,
                    resolution,
                    ..
                } => {
                    let cur = scratch
                        .get(id)
                        .ok_or_else(|| BackendError::new("not_found", format!("{id} not found")))?
                        .clone();
                    if cur.row.v != *version {
                        return Err(BackendError::new("conflict", format!("{id} changed"))
                            .fix("re-read the ticket"));
                    }
                    let info = kind_info(&cur.row.kind).expect("kind");
                    let want = if resolution == "done" {
                        Group::Done
                    } else {
                        Group::Canceled
                    };
                    let st = match status {
                        Some(s) => {
                            if info.group_of(s) != Some(want) {
                                return Err(BackendError::new(
                                    "illegal_state",
                                    format!(
                                        "{s} is not a {} status of {}",
                                        want.as_str(),
                                        cur.row.kind
                                    ),
                                ));
                            }
                            s.clone()
                        }
                        None => info
                            .first_in(want)
                            .ok_or_else(|| {
                                BackendError::new(
                                    "illegal_state",
                                    format!("{} has no {} status", cur.row.kind, want.as_str()),
                                )
                            })?
                            .to_string(),
                    };
                    if cur.row.kind == "question"
                        && cur.row.status != "answered"
                        && resolution == "done"
                    {
                        return Err(BackendError::new(
                            "not_permitted",
                            "only the owner marks a question answered (F-026): use the answer panel",
                        ));
                    }
                    let mut t = cur.clone();
                    t.row.status = st.clone();
                    t.row.group = want;
                    t.row.resolution = Some(resolution.clone());
                    t.row.waiting_on = None;
                    plan.preview
                        .push(format!("{id} status: {} → {st}", cur.row.status));
                    plan.preview
                        .push(format!("{id} resolution: — → {resolution}"));
                    plan.knock_ons.push(format!("{id} closed ({resolution})"));
                    if let Some(h) = &cur.holder {
                        plan.ends_claim = Some(h.agent.clone());
                        plan.knock_ons
                            .push(format!("ends {}'s claim on {id}", h.agent));
                        t.holder = None;
                    }
                    if cur.row.kind == "epic" {
                        let open: Vec<&str> = links
                            .iter()
                            .filter(|l| l.ty == "parent" && l.from == *id)
                            .filter(|l| scratch.get(&l.to).is_some_and(|x| Self::open(x.row.group)))
                            .map(|l| l.to.as_str())
                            .collect();
                        if !open.is_empty() {
                            plan.knock_ons
                                .push(format!("open children: {}", open.join(", ")));
                        }
                    }
                    for l in links.iter().filter(|l| l.ty == "blocks" && l.from == *id) {
                        let others = links
                            .iter()
                            .filter(|o| {
                                o.ty == "blocks"
                                    && o.to == l.to
                                    && o.from != *id
                                    && scratch
                                        .get(&o.from)
                                        .is_some_and(|x| Self::open(x.row.group))
                            })
                            .count();
                        if others == 0 {
                            plan.knock_ons.push(format!("{} unblocked", l.to));
                        }
                    }
                    bump(&mut t);
                    changed(&mut applied, id, &cur, &t);
                    scratch.insert(id.clone(), t);
                }
                Op::Reopen { id, version, .. } => {
                    let cur = scratch
                        .get(id)
                        .ok_or_else(|| BackendError::new("not_found", format!("{id} not found")))?
                        .clone();
                    if cur.row.v != *version {
                        return Err(BackendError::new("conflict", format!("{id} changed")));
                    }
                    let info = kind_info(&cur.row.kind).expect("kind");
                    let st = info
                        .first_in(Group::Todo)
                        .or_else(|| info.first_in(Group::Backlog))
                        .or_else(|| info.first_in(Group::Active))
                        .unwrap_or("todo");
                    let mut t = cur.clone();
                    t.row.status = st.into();
                    t.row.resolution = None;
                    plan.preview
                        .push(format!("{id} status: {} → {st}", cur.row.status));
                    bump(&mut t);
                    changed(&mut applied, id, &cur, &t);
                    scratch.insert(id.clone(), t);
                }
                Op::Create { kind, fields } => {
                    let info = kind_info(kind).ok_or_else(|| {
                        BackendError::new("invalid_argument", format!("no kind {kind}"))
                    })?;
                    let id = format!("FT-{next_ft}");
                    next_ft += 1;
                    let mut t = blank(&id, kind, info.statuses[0].0, info.statuses[0].1);
                    for (n, v) in fields {
                        self.set_field(&mut t, n, Some(v), &mut plan)?;
                    }
                    if t.row.subject.is_empty() {
                        return Err(
                            BackendError::new("invalid_argument", "a subject is required")
                                .fix("type a subject"),
                        );
                    }
                    for d in info.fields.iter().filter(|d| d.required) {
                        if !t.fields.contains_key(d.name) {
                            return Err(BackendError::new(
                                "invalid_argument",
                                format!("{kind} needs {}", d.name),
                            ));
                        }
                    }
                    plan.preview
                        .push(format!("create {id} {kind}: {}", t.row.subject));
                    applied.changes.push(Change {
                        id: id.clone(),
                        before: None,
                        after: Some(t.clone()),
                    });
                    scratch.insert(id, t);
                }
                Op::Link { from, ty, to, .. } => {
                    for end in [from, to] {
                        if end.starts_with("FT-") && !scratch.contains_key(end) {
                            return Err(BackendError::new("not_found", format!("{end} not found")));
                        }
                    }
                    let rec = LinkRec {
                        id: format!("LK-{next_lk}"),
                        from: from.clone(),
                        ty: ty.clone(),
                        to: to.clone(),
                        label: String::new(),
                    };
                    next_lk += 1;
                    plan.preview.push(format!("link {from} {ty} {to}"));
                    links.push(rec.clone());
                    applied.links_added.push(rec);
                }
                Op::Unlink { link, .. } => {
                    let Some(pos) = links.iter().position(|l| l.id == *link) else {
                        return Err(BackendError::new("not_found", format!("{link} not found")));
                    };
                    let rec = links.remove(pos);
                    plan.preview
                        .push(format!("unlink {} {} {}", rec.from, rec.ty, rec.to));
                    applied.links_removed.push(rec);
                }
                Op::Ask {
                    on,
                    subject,
                    choices,
                    recommendation,
                    ..
                } => {
                    let target = scratch
                        .get(on)
                        .ok_or_else(|| BackendError::new("not_found", format!("{on} not found")))?
                        .clone();
                    let id = format!("FT-{next_ft}");
                    next_ft += 1;
                    let info = kind_info("question").expect("question");
                    let mut q = blank(&id, "question", "asked", Group::Waiting);
                    q.row.subject = subject.clone();
                    q.row.waiting_on = Some("owner".into());
                    q.row.category = target.row.category.clone();
                    if !choices.is_empty() {
                        q.fields
                            .insert("choices".into(), Value::List(choices.clone()));
                    }
                    if let Some(r) = recommendation {
                        q.fields
                            .insert("recommendation".into(), Value::Text(r.clone()));
                    }
                    let _ = info;
                    plan.preview
                        .push(format!("create {id} question: {subject}"));
                    plan.knock_ons.push(format!("{on} blocked by {id}"));
                    let mut t = target.clone();
                    let tinfo = kind_info(&t.row.kind).expect("kind");
                    if let Some(w) = tinfo.first_in(Group::Waiting) {
                        plan.knock_ons
                            .push(format!("{on} {} → {w} (waiting on owner)", t.row.status));
                        t.row.status = w.into();
                        t.row.waiting_on = Some("owner".into());
                        bump(&mut t);
                        changed(&mut applied, on, &target, &t);
                        scratch.insert(on.clone(), t);
                    }
                    let rec = LinkRec {
                        id: format!("LK-{next_lk}"),
                        from: id.clone(),
                        ty: "blocks".into(),
                        to: on.clone(),
                        label: String::new(),
                    };
                    next_lk += 1;
                    links.push(rec.clone());
                    applied.links_added.push(rec);
                    applied.changes.push(Change {
                        id: id.clone(),
                        before: None,
                        after: Some(q.clone()),
                    });
                    scratch.insert(id, q);
                }
                Op::Answer {
                    id,
                    version,
                    answer,
                    ..
                } => {
                    if !self.owner {
                        return Err(BackendError::new(
                            "not_permitted",
                            "only the owner writes an answer (F-025)",
                        ));
                    }
                    let cur = scratch
                        .get(id)
                        .ok_or_else(|| BackendError::new("not_found", format!("{id} not found")))?
                        .clone();
                    if cur.row.kind != "question" || cur.row.group.finished() {
                        return Err(BackendError::new(
                            "illegal_state",
                            format!("{id} is not an open question"),
                        ));
                    }
                    if cur.row.v != *version {
                        return Err(BackendError::new("conflict", format!("{id} changed")));
                    }
                    let mut q = cur.clone();
                    q.row.status = "answered".into();
                    q.row.group = Group::Done;
                    q.row.resolution = Some("done".into());
                    q.row.waiting_on = None;
                    q.fields
                        .insert("answer".into(), Value::Text(answer.clone()));
                    plan.preview.push(format!("{id} answer: — → {answer}"));
                    plan.knock_ons
                        .push(format!("{id} {}→answered", cur.row.status));
                    bump(&mut q);
                    changed(&mut applied, id, &cur, &q);
                    scratch.insert(id.clone(), q);
                    // What the question blocked (spec 8.2.1).
                    for l in links.iter().filter(|l| l.ty == "blocks" && l.from == *id) {
                        let Some(x) = scratch.get(&l.to).cloned() else {
                            continue;
                        };
                        let other: Vec<&str> = links
                            .iter()
                            .filter(|o| o.ty == "blocks" && o.to == l.to && o.from != *id)
                            .filter(|o| {
                                scratch
                                    .get(&o.from)
                                    .is_some_and(|b| Self::open(b.row.group))
                            })
                            .map(|o| o.from.as_str())
                            .collect();
                        if !other.is_empty() {
                            plan.knock_ons.push(format!(
                                "{} stays waiting: still blocked by {}",
                                l.to,
                                other.join(", ")
                            ));
                            continue;
                        }
                        if x.row.waiting_on.as_deref() == Some("owner") {
                            let xi = kind_info(&x.row.kind).expect("kind");
                            let back = self
                                .pre_wait
                                .get(&l.to)
                                .cloned()
                                .or_else(|| xi.first_in(Group::Todo).map(String::from))
                                .or_else(|| xi.first_in(Group::Backlog).map(String::from))
                                .unwrap_or_else(|| x.row.status.clone());
                            plan.knock_ons
                                .push(format!("{} waiting(owner)→{back}", l.to));
                            let mut nx = x.clone();
                            nx.row.status = back;
                            nx.row.waiting_on = None;
                            bump(&mut nx);
                            changed(&mut applied, &l.to, &x, &nx);
                            scratch.insert(l.to.clone(), nx);
                        }
                        plan.knock_ons.push(format!("{} unblocked", l.to));
                    }
                }
                Op::SaveView { name, .. } => {
                    let slug = !name.is_empty()
                        && name.len() <= 40
                        && name
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
                    if !slug {
                        return Err(BackendError::new(
                            "invalid_argument",
                            format!("{name:?} is not a view name: use a-z, 0-9 and -"),
                        ));
                    }
                    if self.view_list().iter().any(|v| v.name == *name) {
                        return Err(BackendError::new(
                            "conflict",
                            format!("a view named {name} exists"),
                        ));
                    }
                    plan.preview.push(format!("save view {name}"));
                }
                Op::DeleteView { id, version, .. } => {
                    match self.view_list().iter().find(|v| v.id == *id) {
                        None => {
                            return Err(BackendError::new("not_found", format!("no view {id}")));
                        }
                        Some(v) if v.builtin => {
                            return Err(BackendError::new(
                                "not_permitted",
                                format!("{} is built in", v.name),
                            ));
                        }
                        Some(v) if v.v != *version => {
                            return Err(BackendError::new(
                                "conflict",
                                format!("view {} is at v{}, you read v{version}", v.name, v.v),
                            )
                            .fix("re-read the views"));
                        }
                        Some(v) => plan.preview.push(format!("delete view {}", v.name)),
                    }
                }
                Op::Undo { receipt } => return self.build_undo(receipt),
            }
        }
        Ok((plan, applied))
    }

    fn build_undo(&self, receipt: &str) -> Result<(Plan, Applied)> {
        let rc = self
            .receipts
            .get(receipt)
            .ok_or_else(|| BackendError::new("not_found", format!("no receipt {receipt}")))?;
        let mut plan = Plan::default();
        let mut applied = Applied {
            changes: Vec::new(),
            links_added: rc.links_removed.clone(),
            links_removed: rc.links_added.clone(),
        };
        for ch in &rc.changes {
            let (Some(before), Some(after)) = (&ch.before, &ch.after) else {
                return Err(BackendError::new(
                    "not_supported",
                    "undo of a create is not built yet",
                ));
            };
            let cur = self.get_ref(&ch.id)?;
            let mut restored = cur.clone();
            let names: Vec<String> = diff_fields(before, after);
            for name in &names {
                if cur.show_field(name) != after.show_field(name) {
                    return Err(BackendError::new(
                        "conflict",
                        format!(
                            "{} changed {name} after; undo would revert it",
                            cur.updated_by
                        ),
                    ));
                }
                copy_field(before, &mut restored, name);
                plan.preview.push(format!(
                    "{} {name}: {} → {}",
                    ch.id,
                    dash(&cur.show_field(name)),
                    dash(&before.show_field(name))
                ));
            }
            bump(&mut restored);
            applied.changes.push(Change {
                id: ch.id.clone(),
                before: Some(cur.clone()),
                after: Some(restored),
            });
        }
        for l in &rc.links_added {
            plan.preview
                .push(format!("unlink {} {} {}", l.from, l.ty, l.to));
        }
        for l in &rc.links_removed {
            plan.preview
                .push(format!("link {} {} {}", l.from, l.ty, l.to));
        }
        if plan.preview.is_empty() {
            return Err(BackendError::new("not_supported", "nothing to undo"));
        }
        Ok((plan, applied))
    }

    fn set_field(
        &self,
        t: &mut Ticket,
        name: &str,
        val: Option<&Value>,
        plan: &mut Plan,
    ) -> Result<()> {
        let text = |v: Option<&Value>| match v {
            Some(Value::Text(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let info = kind_info(&t.row.kind).expect("kind");
        match name {
            "subject" => {
                let s = text(val).ok_or_else(|| {
                    BackendError::new("invalid_argument", "subject cannot be empty")
                })?;
                if s.chars().count() > 200 {
                    return Err(BackendError::new(
                        "invalid_argument",
                        "subject is over 200 characters",
                    ));
                }
                t.row.subject = s;
            }
            "status" => {
                let s = text(val).ok_or_else(|| {
                    BackendError::new("invalid_argument", "status cannot be empty")
                })?;
                let g = info.group_of(&s).ok_or_else(|| {
                    BackendError::new(
                        "invalid_argument",
                        format!("{} has no status {s}", t.row.kind),
                    )
                    .fix(format!("one of {}", info.status_names().join(", ")))
                })?;
                if g.finished() {
                    return Err(BackendError::new(
                        "illegal_state",
                        format!("{s} finishes the ticket: close it instead"),
                    ));
                }
                t.row.status = s;
                t.row.group = g;
                if g != Group::Waiting && t.row.waiting_on.as_deref() == Some("owner") {
                    t.row.waiting_on = None;
                }
            }
            "kind" => {
                let k = text(val)
                    .ok_or_else(|| BackendError::new("invalid_argument", "kind cannot be empty"))?;
                let ni = kind_info(&k)
                    .ok_or_else(|| BackendError::new("invalid_argument", format!("no kind {k}")))?;
                if t.row.kind == "question" && t.fields.contains_key("answer") {
                    return Err(BackendError::new(
                        "not_permitted",
                        "only the owner changes the kind of a question (F-026)",
                    ));
                }
                let old = t.row.kind.clone();
                if !ni.statuses.iter().any(|(s, _)| *s == t.row.status) {
                    let g = t.row.group;
                    let st = ni.first_in(g).unwrap_or(ni.statuses[0].0);
                    plan.knock_ons.push(format!(
                        "status {} → {st} (no {} in {k})",
                        t.row.status, t.row.status
                    ));
                    t.row.status = st.into();
                }
                let dropped: Vec<String> = t
                    .fields
                    .keys()
                    .filter(|f| ni.field(f).is_none())
                    .cloned()
                    .collect();
                for f in &dropped {
                    t.fields.remove(f);
                }
                if !dropped.is_empty() {
                    plan.knock_ons
                        .push(format!("fields moved to extra: {}", dropped.join(", ")));
                }
                plan.knock_ons.push(format!("kind {old} → {k}"));
                t.row.kind = k;
            }
            "priority" => {
                let s = text(val).unwrap_or_else(|| "none".into());
                if !super::data::PRIORITIES.contains(&s.as_str()) {
                    return Err(BackendError::new(
                        "invalid_argument",
                        format!("no priority {s}"),
                    ));
                }
                t.row.priority = s;
            }
            "category" => {
                let s = text(val).unwrap_or_else(|| "unsorted".into());
                if !self.categories.contains(&s) {
                    return Err(
                        BackendError::new("invalid_argument", format!("no category {s}"))
                            .fix("pick a category from the list"),
                    );
                }
                t.row.category = s;
            }
            "tags" => {
                t.row.tags = match val {
                    Some(Value::List(l)) => l.clone(),
                    _ => Vec::new(),
                };
            }
            "start" => t.start = text(val),
            "planned" => t.planned = text(val),
            "due" => t.row.due = text(val),
            "waiting_on" => t.row.waiting_on = text(val),
            "body" => t.body = text(val).unwrap_or_default(),
            "origin_note" => t.origin_note = text(val).unwrap_or_default(),
            other => {
                if info.field(other).is_none() {
                    return Err(BackendError::new(
                        "invalid_argument",
                        format!("{} has no field {other}", t.row.kind),
                    ));
                }
                if other == "answer" {
                    return Err(BackendError::new(
                        "not_permitted",
                        "only the owner writes an answer (F-025)",
                    ));
                }
                match val {
                    Some(v) if !v.is_empty() => {
                        t.fields.insert(other.into(), v.clone());
                    }
                    _ => {
                        t.fields.remove(other);
                    }
                }
            }
        }
        Ok(())
    }

    /// The CLU rules the view can trip: waiting needs `waiting_on` (TK-002),
    /// required kind fields.
    fn check_rules(&self, t: &Ticket) -> Result<()> {
        if t.row.group == Group::Waiting
            && t.row.waiting_on.is_none()
            && !(t.row.kind == "question" && t.row.status == "asked")
        {
            return Err(BackendError::new(
                "illegal_state",
                format!("{} is waiting: say what on (waiting on)", t.row.id),
            )
            .fix("set waiting_on in the same edit"));
        }
        let info = kind_info(&t.row.kind).expect("kind");
        for d in info.fields.iter().filter(|d| d.required) {
            if !t.fields.contains_key(d.name) {
                return Err(BackendError::new(
                    "illegal_state",
                    format!("{} needs {} to be a {}", t.row.id, d.name, t.row.kind),
                ));
            }
        }
        Ok(())
    }
}

fn dash(s: &str) -> String {
    if s.is_empty() {
        "—".into()
    } else {
        s.replace('\n', " ")
    }
}

const DIFF_FIELDS: [&str; 12] = [
    "subject",
    "status",
    "kind",
    "priority",
    "category",
    "tags",
    "start",
    "planned",
    "due",
    "waiting_on",
    "resolution",
    "body",
];

/// The fields that differ between two versions of a ticket.
fn diff(before: &Ticket, after: &Ticket) -> Vec<FieldChange> {
    DIFF_FIELDS
        .iter()
        .filter_map(|f| {
            let (a, b) = (before.show_field(f), after.show_field(f));
            (a != b).then(|| FieldChange {
                field: (*f).into(),
                from: Some(a),
                to: Some(b),
            })
        })
        .collect()
}

fn bump(t: &mut Ticket) {
    t.row.v += 1;
    t.history_len += 1;
    t.updated_by = "flynn".into();
    t.row.updated = NOW.into();
}

fn changed(a: &mut Applied, id: &str, before: &Ticket, after: &Ticket) {
    // Several ops on one ticket in a batch collapse to its first before.
    if let Some(c) = a.changes.iter_mut().find(|c| c.id == id) {
        c.after = Some(after.clone());
    } else {
        a.changes.push(Change {
            id: id.into(),
            before: Some(before.clone()),
            after: Some(after.clone()),
        });
    }
}

fn blank(id: &str, kind: &str, status: &str, group: Group) -> Ticket {
    Ticket {
        row: Row {
            id: id.into(),
            v: 1,
            kind: kind.into(),
            subject: String::new(),
            status: status.into(),
            group,
            lane: Lane::Todo,
            category: "unsorted".into(),
            priority: "none".into(),
            tags: Vec::new(),
            due: None,
            holder: None,
            overdue: false,
            repeats: false,
            urgency: 0,
            blocked_by: Vec::new(),
            waiting_on: None,
            resolution: None,
            choices: 0,
            recommendation: None,
            sparked_by: None,
            updated: NOW.into(),
            unseen: 0,
        },
        body: String::new(),
        origin_note: String::new(),
        start: None,
        planned: None,
        fields: BTreeMap::new(),
        holder: None,
        epic: None,
        project: None,
        links: Vec::new(),
        attachments: Vec::new(),
        comments: Vec::new(),
        created: "2026-12-05".into(),
        created_by: "flynn".into(),
        updated_by: "flynn".into(),
        history_len: 1,
        seen: 0,
        changes: Vec::new(),
    }
}

const BASE_NAMES: [&str; 14] = [
    "subject",
    "status",
    "kind",
    "priority",
    "category",
    "tags",
    "start",
    "planned",
    "due",
    "waiting_on",
    "body",
    "origin_note",
    "resolution",
    "holder",
];

fn all_field_names(a: &Ticket, b: &Ticket) -> Vec<String> {
    let mut names: Vec<String> = BASE_NAMES.iter().map(|s| s.to_string()).collect();
    for k in a.fields.keys().chain(b.fields.keys()) {
        if !names.contains(k) {
            names.push(k.clone());
        }
    }
    names
}

fn diff_fields(a: &Ticket, b: &Ticket) -> Vec<String> {
    all_field_names(a, b)
        .into_iter()
        .filter(|n| a.show_field(n) != b.show_field(n))
        .collect()
}

fn copy_field(from: &Ticket, to: &mut Ticket, name: &str) {
    match name {
        "subject" => to.row.subject = from.row.subject.clone(),
        "status" => {
            to.row.status = from.row.status.clone();
            to.row.group = from.row.group;
        }
        "kind" => to.row.kind = from.row.kind.clone(),
        "priority" => to.row.priority = from.row.priority.clone(),
        "category" => to.row.category = from.row.category.clone(),
        "tags" => to.row.tags = from.row.tags.clone(),
        "start" => to.start = from.start.clone(),
        "planned" => to.planned = from.planned.clone(),
        "due" => to.row.due = from.row.due.clone(),
        "waiting_on" => to.row.waiting_on = from.row.waiting_on.clone(),
        "resolution" => to.row.resolution = from.row.resolution.clone(),
        "body" => to.body = from.body.clone(),
        "origin_note" => to.origin_note = from.origin_note.clone(),
        other => match from.fields.get(other) {
            Some(v) => {
                to.fields.insert(other.into(), v.clone());
            }
            None => {
                to.fields.remove(other);
            }
        },
    }
}

/// A column's text for filtering and sorting (stored or computed).
pub fn field_text(t: &Ticket, field: &str) -> String {
    let r = &t.row;
    match field {
        "id" => r.id.clone(),
        "group" => r.group.as_str().into(),
        "lane" => r.lane.id().into(),
        "overdue" => r.overdue.to_string(),
        "ready" => {
            (r.group == Group::Todo && r.blocked_by.is_empty() && t.holder.is_none()).to_string()
        }
        "urgency" => r.urgency.to_string(),
        "holder" => r.holder.clone().unwrap_or_default(),
        "blocked" => (!r.blocked_by.is_empty()).to_string(),
        other => t.show_field(other),
    }
}

/// The made-up Markdown attachment of FT-88.
const FAKE_NOTES: &str = "# Firmware notes\n\nThe controller runs **v1.4** since the update.\n\n- float voltage: 27.0 V\n- absorb: 28.8 V for 2 h\n- equalise: off\n\n## Before updating\n\nSave the settings screen as a photo first.\n";

/// The made-up PDF's text, page by page.
const FAKE_PDF: [&str; 3] = [
    "Charge controller manual v1.4\n\n1 Safety\nDisconnect the panels before servicing.",
    "2 Settings\nFloat voltage, absorb voltage and time, equalise.\nThe firmware keeps settings across an update.",
    "3 Firmware update\nHold SET while powering on. The update takes two minutes.",
];

/// A made-up page: a white sheet with grey text bars, a coloured header
/// band whose hue changes per page, and a photo-like gradient for images.
fn fake_picture(photo: bool, page: u32, width: u32) -> crate::viewer::Picture {
    let w = width.clamp(8, 2048);
    let h = if photo { w * 3 / 4 } else { w * 22 / 17 };
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let px: [u8; 3] = if photo {
                let r = (x * 255 / w) as u8;
                let g = (y * 255 / h) as u8;
                [r / 2 + 60, g / 2 + 70, 140]
            } else {
                let fy = y * 100 / h;
                let fx = x * 100 / w;
                if fy < 9 {
                    [[40, 110, 160], [150, 90, 40], [60, 140, 80]][(page as usize + 2) % 3]
                } else if (12..90).contains(&fy) && (8..92).contains(&fx) && fy % 4 == 0 {
                    // a text line, ragged at the right
                    if fx < 92 - (fy * 7) % 30 {
                        [120, 120, 120]
                    } else {
                        [250, 250, 248]
                    }
                } else {
                    [250, 250, 248]
                }
            };
            rgb.extend_from_slice(&px);
        }
    }
    crate::viewer::Picture {
        width: w,
        height: h,
        rgb,
    }
}

impl crate::viewer::ViewSource for FakeBackend {
    fn view_open(&mut self, blob: &str) -> std::result::Result<crate::viewer::ViewDoc, String> {
        use crate::viewer::{ViewDoc, ViewFormat};
        self.calls.push(format!("view_open {blob}"));
        let doc = |format, media: &str, pages, text: Option<String>| ViewDoc {
            format,
            media: media.into(),
            size: 48_213,
            pages,
            editable: format == ViewFormat::Markdown,
            text,
            note: None,
        };
        match blob {
            "b:1" => Ok(doc(
                ViewFormat::Pdf,
                "application/pdf",
                3,
                Some(FAKE_PDF[0].into()),
            )),
            "b:2" => Ok(doc(ViewFormat::Image, "image/jpeg", 1, None)),
            b => match self.view_texts.get(b) {
                Some(t) => Ok(doc(ViewFormat::Markdown, "text/plain", 1, Some(t.clone()))),
                None => Err(format!("{b} is not a stored file")),
            },
        }
    }

    fn view_page(
        &mut self,
        blob: &str,
        page: u32,
        width: u32,
    ) -> std::result::Result<crate::viewer::Picture, String> {
        self.calls.push(format!("view_page {blob} {page} {width}"));
        match (blob, page) {
            ("b:1", 1..=3) => Ok(fake_picture(false, page, width)),
            ("b:2", 1) => Ok(fake_picture(true, 1, width)),
            _ => Err(format!("no page {page}")),
        }
    }

    fn view_texts(&mut self, blob: &str) -> std::result::Result<Vec<String>, String> {
        match blob {
            "b:1" => Ok(FAKE_PDF.iter().map(|t| (*t).to_owned()).collect()),
            b => self
                .view_texts
                .get(b)
                .map(|t| vec![t.clone()])
                .ok_or_else(|| "no text".into()),
        }
    }

    fn view_save(
        &mut self,
        lk: &str,
        from: &str,
        _filename: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(String, String), String> {
        self.calls.push(format!("view_save {lk} {key}"));
        let holder = self
            .tickets
            .values_mut()
            .flat_map(|t| t.attachments.iter_mut())
            .find(|a| a.lk == lk)
            .ok_or_else(|| format!("conflict: {lk} is no longer attached (someone saved first)"))?;
        if holder.blob != from {
            return Err(format!(
                "conflict: {lk} now holds another version; read it again"
            ));
        }
        let new = format!("b:{}", 100 + self.view_saves.len());
        holder.blob = new.clone();
        let new_lk = format!("LK-{}", 950 + self.view_saves.len());
        holder.lk = new_lk.clone();
        self.view_texts.insert(new.clone(), text.to_owned());
        self.view_saves
            .push((lk.to_owned(), from.to_owned(), new.clone()));
        Ok((new, new_lk))
    }

    fn view_comment(
        &mut self,
        owner: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(), String> {
        TicketsBackend::comment(self, owner, text, key)
            .map(|_| ())
            .map_err(|e| e.message)
    }
}

impl FakeBackend {
    /// The made-up Mac's completions of `partial` (one level, like a shell).
    fn fake_complete(&self, partial: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in self.files.keys() {
            let Some(rest) = p.strip_prefix(partial) else {
                continue;
            };
            // the next path segment after what was typed
            let cut = rest
                .find('/')
                .map_or(p.len(), |i| p.len() - rest.len() + i + 1);
            let c = p[..cut].to_string();
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out.sort();
        out
    }
}

impl TicketsBackend for FakeBackend {
    fn is_owner(&self) -> bool {
        self.owner
    }

    fn views(&mut self) -> Result<Vec<SavedView>> {
        self.calls.push("views".into());
        Ok(self.view_list())
    }

    fn capture(&mut self, subjects: &[String], key: &str) -> Result<Receipt> {
        self.calls.push(format!("capture {} {key}", subjects.len()));
        if let Some((_, rc)) = self.keys.get(key) {
            return Ok(rc.clone());
        }
        if subjects.is_empty() {
            return Err(BackendError::new("invalid_argument", "nothing to capture"));
        }
        if subjects.len() > 200 {
            return Err(BackendError::new(
                "too_many",
                format!("{} ideas: the limit is 200 per capture", subjects.len()),
            )
            .fix("capture in pieces"));
        }
        let mut applied = Applied {
            changes: Vec::new(),
            links_added: Vec::new(),
            links_removed: Vec::new(),
        };
        let mut created = Vec::new();
        for subject in subjects {
            if subject.trim().is_empty() || subject.chars().count() > 200 {
                return Err(BackendError::new(
                    "invalid_argument",
                    format!("{subject:?} is not a subject (1 to 200 characters)"),
                ));
            }
        }
        for subject in subjects {
            let id = format!("FT-{}", self.next_ft);
            self.next_ft += 1;
            let info = kind_info("idea").expect("idea");
            let mut t = blank(&id, "idea", info.statuses[0].0, info.statuses[0].1);
            t.row.subject = subject.trim().into();
            applied.changes.push(Change {
                id: id.clone(),
                before: None,
                after: Some(t.clone()),
            });
            self.tickets.insert(id.clone(), t);
            created.push(id);
        }
        self.refresh_all();
        let id = format!("rc-{}", self.next_rc);
        self.next_rc += 1;
        self.receipts.insert(id.clone(), applied);
        let rc = Receipt {
            id,
            summary: format!("captured {} idea(s)", created.len()),
            created,
            undoable: false,
        };
        self.keys.insert(key.into(), ("capture".into(), rc.clone()));
        Ok(rc)
    }

    fn today(&self) -> String {
        self.today.clone()
    }

    fn find(&mut self, q: &Query) -> Result<Page> {
        self.calls.push("find".into());
        let mut rows: Vec<&Ticket> = self
            .tickets
            .values()
            .filter(|t| self.matches(t, q))
            .collect();
        let mut keys: Vec<(String, bool)> = Vec::new();
        if let Some(g) = &q.group_by {
            keys.push((g.clone(), false));
        }
        keys.extend(q.order.iter().map(|k| (k.field.clone(), k.desc)));
        rows.sort_by(|a, b| {
            for (field, desc) in &keys {
                let (x, y) = (field_text(a, field), field_text(b, field));
                let ord = match (x.parse::<i64>(), y.parse::<i64>()) {
                    (Ok(p), Ok(q)) => p.cmp(&q),
                    _ => {
                        // Empty dates and values sort last either way.
                        match (x.is_empty(), y.is_empty()) {
                            (true, false) => return std::cmp::Ordering::Greater,
                            (false, true) => return std::cmp::Ordering::Less,
                            _ => x.cmp(&y),
                        }
                    }
                };
                let ord = if *desc { ord.reverse() } else { ord };
                if ord.is_ne() {
                    return ord;
                }
            }
            a.row.id.cmp(&b.row.id)
        });
        let count = rows.len();
        let start: usize = match &q.cursor {
            None => 0,
            Some(c) => c
                .strip_prefix("c")
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| BackendError::new("cursor_invalid", format!("bad cursor {c}")))?,
        };
        let take = q.limit.min(self.page_size).max(1);
        let end = (start + take).min(count);
        let page: Vec<Row> = rows
            .into_iter()
            .skip(start)
            .take(end.saturating_sub(start))
            .map(|t| {
                let mut row = t.row.clone();
                row.unseen = self.unseen_count(&row.id);
                row
            })
            .collect();
        Ok(Page {
            rows: page,
            count,
            next_cursor: (end < count).then(|| format!("c{end}")),
            truncated: false,
        })
    }

    fn get(&mut self, id: &str) -> Result<Ticket> {
        self.calls.push(format!("get {id}"));
        let mut t = self.get_ref(id).cloned()?;
        self.decorate(&mut t);
        Ok(t)
    }

    fn complete_path(&mut self, partial: &str) -> Vec<String> {
        self.calls.push(format!("complete {partial}"));
        self.fake_complete(partial)
    }

    fn attach_file(&mut self, id: &str, path: &str, key: &str, confirmed: bool) -> Result<String> {
        self.calls
            .push(format!("attach_file {id} {path} {key} {confirmed}"));
        let size = *self
            .files
            .get(path)
            .ok_or_else(|| BackendError::new("not_found", format!("{path}: no such file")))?;
        if size > 1024 * 1024 {
            return Err(BackendError::new(
                "too_large",
                format!(
                    "{path} is {:.1} MiB; PORTAL sends files up to 1 MiB for now",
                    size as f64 / 1048576.0
                ),
            ));
        }
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let n = self.view_saves.len()
            + 200
            + self
                .tickets
                .values()
                .map(|t| t.attachments.len())
                .sum::<usize>();
        let t = self
            .tickets
            .get_mut(id)
            .ok_or_else(|| BackendError::new("not_found", format!("{id} does not exist")))?;
        t.attachments.push(super::data::Attachment {
            blob: format!("b:{n}"),
            filename: name.clone(),
            mime: if name.ends_with(".pdf") {
                "application/pdf"
            } else if name.ends_with(".png") {
                "image/png"
            } else {
                "text/plain"
            }
            .into(),
            lk: format!("LK-{n}"),
        });
        Ok(name)
    }

    fn categories(&mut self) -> Result<Vec<String>> {
        Ok(self.categories.clone())
    }

    fn pick(&mut self, kind: PickKind, text: &str) -> Result<Vec<PickItem>> {
        self.calls.push(format!("pick {text}"));
        let n = text.to_lowercase();
        let bare = n.trim_start_matches("ft-").trim_start_matches("as-");
        Ok(match kind {
            PickKind::Ticket => self
                .tickets
                .values()
                .filter(|t| {
                    n.is_empty()
                        || t.row.subject.to_lowercase().contains(&n)
                        || t.row.id.to_lowercase().contains(&n)
                        || t.row.id.trim_start_matches("FT-") == bare
                })
                .take(8)
                .map(|t| PickItem {
                    id: t.row.id.clone(),
                    label: t.row.subject.clone(),
                })
                .collect(),
            PickKind::Asset => self
                .assets
                .iter()
                .filter(|a| {
                    n.is_empty()
                        || a.label.to_lowercase().contains(&n)
                        || a.id.to_lowercase().contains(&n)
                })
                .cloned()
                .collect(),
        })
    }

    fn plan(&mut self, ops: &[Op]) -> Result<Plan> {
        self.calls.push("plan".into());
        let (mut plan, _) = self.build(ops)?;
        plan.expires_in_s = 300;
        for op in ops {
            match op {
                Op::Update { .. } | Op::Reopen { .. } => plan.effects.updated += 1,
                Op::Close { .. } => plan.effects.closed += 1,
                Op::Create { .. } | Op::Ask { .. } | Op::SaveView { .. } => {
                    plan.effects.created += 1;
                }
                Op::DeleteView { .. } => plan.effects.updated += 1,
                Op::Answer { .. } => plan.effects.closed += 1,
                Op::Link { .. } | Op::Unlink { .. } => plan.effects.linked += 1,
                Op::Undo { .. } => {}
            }
        }
        plan.plan_id = format!("pl-{}", self.next_plan);
        self.next_plan += 1;
        self.plans
            .insert(plan.plan_id.clone(), (ops.to_vec(), plan.clone()));
        Ok(plan)
    }

    fn apply(&mut self, plan_id: &str, key: &str) -> Result<Receipt> {
        self.calls.push(format!("apply {key}"));
        if let Some((used_for, rc)) = self.keys.get(key) {
            return if used_for == plan_id {
                Ok(rc.clone())
            } else {
                Err(BackendError::new(
                    "idempotency_key_reused",
                    format!("{key} was used for {used_for}"),
                ))
            };
        }
        if self.expired.iter().any(|p| p == plan_id) {
            return Err(
                BackendError::new("plan_expired", format!("{plan_id} timed out")).fix("plan again"),
            );
        }
        let (ops, _) = self
            .plans
            .remove(plan_id)
            .ok_or_else(|| BackendError::new("plan_not_found", format!("no plan {plan_id}")))?;
        // Re-run on the live state: a write since the plan refuses it.
        let (_, applied) = self.build(&ops)?;
        let mut created = Vec::new();
        for ch in &applied.changes {
            match &ch.after {
                Some(t) => {
                    if ch.before.is_none() {
                        created.push(t.row.id.clone());
                        let n: u32 = t.row.id.trim_start_matches("FT-").parse().unwrap_or(0);
                        self.next_ft = self.next_ft.max(n + 1);
                    }
                    self.tickets.insert(ch.id.clone(), t.clone());
                }
                None => {
                    self.tickets.remove(&ch.id);
                }
            }
        }
        for l in &applied.links_removed {
            self.links.retain(|x| x.id != l.id);
        }
        for l in &applied.links_added {
            let n: u32 = l.id.trim_start_matches("LK-").parse().unwrap_or(0);
            self.next_lk = self.next_lk.max(n + 1);
            self.links.push(l.clone());
        }
        for ch in &applied.changes {
            if let (Some(b), Some(a)) = (&ch.before, &ch.after) {
                let fields = diff(b, a);
                if !fields.is_empty() {
                    self.hist.entry(ch.id.clone()).or_default().push(Hist {
                        version: a.row.v,
                        receipt: format!("rc-a{}", a.row.v),
                        agent: "portal".into(),
                        role: "agent".into(),
                        op: "update".into(),
                        fields,
                        reasons: Vec::new(),
                        mine: true,
                        at: Some("15:50".into()),
                    });
                }
            }
        }
        for ch in &applied.changes {
            if let (Some(b), Some(a)) = (&ch.before, &ch.after)
                && b.row.status != a.row.status
                && a.row.waiting_on.as_deref() == Some("owner")
            {
                self.pre_wait.insert(ch.id.clone(), b.row.status.clone());
            }
        }
        for op in &ops {
            match op {
                Op::SaveView {
                    name,
                    query,
                    shared,
                    ..
                } => {
                    let id = format!("VW-{}", self.next_vw);
                    self.next_vw += 1;
                    self.saved.push(SavedView {
                        id,
                        name: name.clone(),
                        query: query.clone(),
                        builtin: false,
                        shared: *shared,
                        v: 1,
                    });
                }
                Op::DeleteView { id, .. } => self.saved.retain(|v| v.id != *id),
                _ => {}
            }
        }
        // A claim ends when the owner edits (spec §8.2.2, F-020 #3).
        for ch in &applied.changes {
            if let Some(t) = self.tickets.get_mut(&ch.id)
                && ch.before.as_ref().is_some_and(|b| b.holder.is_some())
            {
                t.holder = None;
            }
        }
        self.refresh_all();
        let id = format!("rc-{}", self.next_rc);
        self.next_rc += 1;
        // The receipt keeps the state after refresh for undo checks.
        let mut applied = applied;
        for ch in &mut applied.changes {
            if let Some(t) = self.tickets.get(&ch.id) {
                ch.after = Some(t.clone());
            }
        }
        self.receipts.insert(id.clone(), applied);
        self.applied.push(ops);
        let rc = Receipt {
            id,
            summary: format!("{} change(s)", self.receipts.len()),
            created,
            undoable: true,
        };
        self.keys.insert(key.into(), (plan_id.into(), rc.clone()));
        Ok(rc)
    }

    fn comment(&mut self, id: &str, body: &str, key: &str) -> Result<Receipt> {
        self.calls.push(format!("comment {key}"));
        if let Some((_, rc)) = self.keys.get(key) {
            return Ok(rc.clone());
        }
        let t = self
            .tickets
            .get_mut(id)
            .ok_or_else(|| BackendError::new("not_found", format!("{id} not found")))?;
        if body.trim().is_empty() {
            return Err(BackendError::new(
                "invalid_argument",
                "a comment cannot be empty",
            ));
        }
        let no = t.comments.len() as u32 + 1;
        t.comments.push(Comment {
            no,
            by: "flynn".into(),
            at: "15:50".into(),
            body: body.into(),
        });
        let rc = format!("rc-{}", self.next_rc);
        self.next_rc += 1;
        let r = Receipt {
            id: rc,
            summary: format!("{id}#c{no}"),
            created: vec![format!("{id}#c{no}")],
            undoable: false,
        };
        self.keys.insert(key.into(), (id.into(), r.clone()));
        Ok(r)
    }

    fn mark_seen(&mut self, items: Option<&[(String, u32)]>, key: &str) -> Result<usize> {
        self.calls.push(match items {
            Some(i) => format!(
                "mark_seen {}",
                i.iter()
                    .map(|(id, v)| format!("{id}@{v}"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            None => "mark_seen all".into(),
        });
        let targets: Vec<(String, u32)> = match items {
            Some(i) => i.to_vec(),
            None => self
                .tickets
                .values()
                .map(|t| (t.row.id.clone(), t.row.v))
                .collect(),
        };
        let mut moved = 0;
        for (id, v) in targets {
            // Never past what was looked at, and never past the head.
            let Some(head) = self.tickets.get(&id).map(|t| t.row.v) else {
                continue;
            };
            let v = v.min(head);
            let cur = self.seen.get(&id).copied().unwrap_or(0);
            if v > cur {
                self.seen.insert(id, v);
                moved += 1;
            }
        }
        // The key binds only when a marker moved (spec 11.4).
        if moved > 0 {
            self.keys.insert(
                key.into(),
                (
                    "mark_seen".into(),
                    Receipt {
                        id: format!("seen-{moved}"),
                        summary: format!("{moved} marker(s) moved"),
                        created: Vec::new(),
                        undoable: false,
                    },
                ),
            );
        }
        Ok(moved)
    }

    fn release(&mut self, claims: &[ClaimRef], reason: &str, key: &str) -> Result<Receipt> {
        self.calls
            .push(format!("release {} {reason}", claims.len()));
        if let Some((_, rc)) = self.keys.get(key) {
            return Ok(rc.clone());
        }
        // All or nothing: check every claim first (spec 8.2.2).
        let mut ids = Vec::new();
        for c in claims {
            let Some(t) = self
                .tickets
                .values()
                .find(|t| t.holder.as_ref().is_some_and(|h| h.claim == c.claim))
            else {
                return Err(BackendError::new(
                    "claim_not_found",
                    format!("no claim {}", c.claim),
                ));
            };
            match &c.token {
                None if !self.owner => {
                    return Err(BackendError::new(
                        "not_permitted",
                        "releasing a claim without its token is for the owner",
                    )
                    .fix("give the claim token, or ask the owner"));
                }
                Some(tok) if *tok != format!("tok-{}", c.claim) && !self.owner => {
                    return Err(BackendError::new(
                        "not_permitted",
                        "that is not the claim's token",
                    ));
                }
                _ => {}
            }
            ids.push(t.row.id.clone());
        }
        for id in &ids {
            if let Some(t) = self.tickets.get_mut(id) {
                t.holder = None;
            }
        }
        self.refresh_all();
        let rc = format!("rc-{}", self.next_rc);
        self.next_rc += 1;
        let r = Receipt {
            id: rc,
            summary: format!("released {}", ids.join(", ")),
            created: Vec::new(),
            undoable: false,
        };
        self.keys.insert(key.into(), (ids.join(","), r.clone()));
        Ok(r)
    }
}
