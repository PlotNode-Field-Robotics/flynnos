//! Incident grouping: one problem, one incident.
//!
//! Each device has a small [`DependencyMap`]: what feeds what. A drive
//! feeds a mount, the mount feeds Jellyfin and the downloaders. Events are
//! placed on the map by their fields (`uuid`, `mount`, `unit`,
//! `container`...). The [`IncidentGrouper`] merges events on one device
//! that are related on the map (one feeds the other, or they share an
//! upstream node) and arrive within the window into one [`Incident`],
//! whose cause is the most upstream event seen. A USB drop, a failed
//! mount, Jellyfin "file not found" and a Sonarr "missing" alarm become
//! one incident caused by the drive.
//!
//! ```text
//! [node.media_drive]
//! kind  = "drive"
//! match = ["uuid=0000-TEST", "label=media"]
//! feeds = ["media_mount"]
//!
//! [node.media_mount]
//! kind  = "mount"
//! match = ["mount=/mnt/media"]
//! feeds = ["jellyfin", "sonarr"]
//! ```
//!
//! A node's `match` entries are `field=value`; an event is on the node when
//! any entry holds ([`crate::wire::Event::field`] names the field).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Deserialize;

use crate::Error;
use crate::hash;
use crate::wire::{Cause, Event, INCIDENT_V, Incident, IncidentEvent};

/// Most nodes in one map.
pub const MAX_NODES: usize = 512;
/// Most distinct fingerprints kept in one incident (counts still add up).
pub const MAX_EVENTS_PER_INCIDENT: usize = 256;
/// Most open incidents per grouper; the oldest is closed past this.
pub const MAX_OPEN: usize = 1024;

/// One thing on a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// What it is: `drive`, `mount`, `service`, `container`, `network`...
    pub kind: String,
    /// `(field, value)` pairs that put an event on this node.
    pub matches: Vec<(String, String)>,
    /// The nodes this one feeds.
    pub feeds: Vec<String>,
    /// Roles this node gives a matching event (for playbook `device_role`).
    pub roles: Vec<String>,
    /// Whether its units, containers and mounts should be running (FT-1374).
    /// `None`: the node is topology only.
    pub expect: Option<Expect>,
    /// Why, in the owner's words.
    pub why: Option<String>,
}

/// What `expect = ` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// It should be running.
    Running,
    /// It is off on purpose.
    Off,
}

/// What kind of thing an expected item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemKind {
    Unit,
    Container,
    Mount,
}

impl ItemKind {
    /// The word, as a `match` entry's field.
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Unit => "unit",
            ItemKind::Container => "container",
            ItemKind::Mount => "mount",
        }
    }
}

/// One thing a map says should, or should not, be running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    pub kind: ItemKind,
    /// The unit (with its suffix), container or mount target.
    pub name: String,
    pub expect: Expect,
    pub why: Option<String>,
}

/// Longest `why`.
const MAX_WHY: usize = 200;
/// The unit suffixes `expect` can judge: what a report's units are.
const EXPECT_SUFFIXES: &[&str] = &[".service", ".socket", ".timer"];

/// The `match` entries of a node that name a thing to watch.
fn items_of(n: &Node) -> impl Iterator<Item = (ItemKind, String)> + '_ {
    n.matches.iter().filter_map(|(k, v)| {
        let kind = match k.as_str() {
            "unit" => ItemKind::Unit,
            "container" => ItemKind::Container,
            "mount" => ItemKind::Mount,
            _ => return None,
        };
        Some((kind, v.clone()))
    })
}

/// A unit as `expect` watches it: `.service` when no suffix is written,
/// `None` for another kind of unit.
fn unit_item(name: &str) -> Option<String> {
    if EXPECT_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        return Some(name.to_string());
    }
    (!crate::planner::plausible_unit(name)).then(|| format!("{name}.service"))
}

fn item_name(kind: ItemKind, v: &str) -> String {
    match kind {
        ItemKind::Unit => unit_item(v).unwrap_or_else(|| v.to_string()),
        // as the mount table writes it
        ItemKind::Mount if v.len() > 1 => v.trim_end_matches('/').to_string(),
        _ => v.to_string(),
    }
}

/// A device's dependency map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DependencyMap {
    nodes: BTreeMap<String, Node>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNode {
    kind: String,
    #[serde(default, rename = "match")]
    matches: Vec<String>,
    #[serde(default)]
    feeds: Vec<String>,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    expect: Option<String>,
    #[serde(default)]
    why: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMap {
    #[serde(default)]
    node: BTreeMap<String, RawNode>,
}

impl DependencyMap {
    /// Parse a map from TOML (`[node.<name>]` tables). Refuses unknown
    /// `feeds` targets and cycles.
    pub fn parse(text: &str) -> Result<DependencyMap, Error> {
        let raw: RawMap = toml::from_str(text)
            .map_err(|e| Error::new("dependency map", e.message().to_string()))?;
        let mut map = DependencyMap::default();
        for (name, r) in raw.node {
            let matches = r
                .matches
                .iter()
                .map(|m| {
                    m.split_once('=')
                        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .ok_or_else(|| {
                            Error::new(
                                format!("node {name}"),
                                format!("match {m:?}: write field=value"),
                            )
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let bad = |m: &str| Error::new(format!("node {name}"), m.to_string());
            let expect = match r.expect.as_deref() {
                None => None,
                Some("running") => Some(Expect::Running),
                Some("off") => Some(Expect::Off),
                Some(_) => return Err(bad("expect is \"running\" or \"off\"")),
            };
            if let Some(why) = &r.why {
                if expect.is_none() {
                    return Err(bad("why goes with expect"));
                }
                if why.len() > MAX_WHY || why.chars().any(char::is_control) {
                    return Err(bad("why is one line of at most 200 bytes"));
                }
            }
            let node = Node {
                kind: r.kind,
                matches,
                feeds: r.feeds,
                roles: r.roles,
                expect,
                why: r.why,
            };
            if expect.is_some() && items_of(&node).next().is_none() {
                return Err(bad("expect needs a unit=, container= or mount= match"));
            }
            if expect.is_some()
                && items_of(&node).any(|(k, v)| k == ItemKind::Unit && unit_item(&v).is_none())
            {
                return Err(bad("expect watches .service, .socket and .timer units"));
            }
            map.add(&name, node)?;
        }
        map.check()?;
        // one thing cannot be both
        let mut seen: BTreeMap<(ItemKind, String), Expect> = BTreeMap::new();
        for n in map.nodes.values() {
            let Some(expect) = n.expect else { continue };
            for (kind, v) in items_of(n) {
                let v = item_name(kind, &v);
                if seen
                    .insert((kind, v.clone()), expect)
                    .is_some_and(|o| o != expect)
                {
                    return Err(Error::new(
                        "dependency map",
                        format!("{} {v} is expected both running and off", kind.as_str()),
                    ));
                }
            }
        }
        Ok(map)
    }

    /// Add a node (call [`DependencyMap::check`] when done).
    pub fn add(&mut self, name: &str, node: Node) -> Result<(), Error> {
        if self.nodes.len() >= MAX_NODES {
            return Err(Error::new("dependency map", "too many nodes"));
        }
        self.nodes.insert(name.to_string(), node);
        Ok(())
    }

    /// Every `feeds` names a node, and nothing feeds itself in a loop.
    pub fn check(&self) -> Result<(), Error> {
        for (name, n) in &self.nodes {
            if let Some(bad) = n.feeds.iter().find(|f| !self.nodes.contains_key(*f)) {
                return Err(Error::new(
                    format!("node {name}"),
                    format!("feeds unknown node {bad}"),
                ));
            }
        }
        for name in self.nodes.keys() {
            if self.downstream(name).contains(name.as_str()) {
                return Err(Error::new(format!("node {name}"), "is part of a cycle"));
            }
        }
        Ok(())
    }

    /// Every unit, container and mount the map expects running or off, once
    /// each.
    pub fn expected(&self) -> Vec<Expected> {
        let mut out: BTreeMap<(ItemKind, String), Expected> = BTreeMap::new();
        for n in self.nodes.values() {
            let Some(expect) = n.expect else { continue };
            for (kind, v) in items_of(n) {
                let name = item_name(kind, &v);
                out.entry((kind, name.clone())).or_insert(Expected {
                    kind,
                    name,
                    expect,
                    why: n.why.clone(),
                });
            }
        }
        out.into_values().collect()
    }

    /// The node names.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.nodes.keys().map(String::as_str)
    }

    /// A node by name.
    pub fn node(&self, name: &str) -> Option<&Node> {
        self.nodes.get(name)
    }

    /// The node an event is on: the first (by name) with a matching entry.
    pub fn node_for(&self, e: &Event) -> Option<&str> {
        self.nodes
            .iter()
            .find(|(_, n)| {
                n.matches
                    .iter()
                    .any(|(k, v)| e.field(k) == Some(v.as_str()))
            })
            .map(|(name, _)| name.as_str())
    }

    /// Every role any node of this map (one device's) holds.
    pub fn all_roles(&self) -> BTreeSet<String> {
        self.nodes
            .values()
            .flat_map(|n| n.roles.iter().cloned())
            .collect()
    }

    /// The roles an event gets from its node and everything upstream of it.
    pub fn roles_for(&self, e: &Event) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        if let Some(n) = self.node_for(e) {
            let mut all = self.upstream(n);
            all.insert(n);
            for name in all {
                if let Some(node) = self.nodes.get(name) {
                    out.extend(node.roles.iter().cloned());
                }
            }
        }
        out
    }

    /// Everything `name` feeds, directly or not (not `name` itself unless
    /// there is a cycle).
    pub fn downstream(&self, name: &str) -> BTreeSet<&str> {
        let mut seen = BTreeSet::new();
        let mut q: VecDeque<&str> = VecDeque::new();
        if let Some(n) = self.nodes.get(name) {
            q.extend(n.feeds.iter().map(String::as_str));
        }
        while let Some(x) = q.pop_front() {
            if seen.insert(x)
                && let Some(n) = self.nodes.get(x)
            {
                q.extend(n.feeds.iter().map(String::as_str));
            }
        }
        seen
    }

    /// Everything that feeds `name`, directly or not.
    pub fn upstream(&self, name: &str) -> BTreeSet<&str> {
        self.nodes
            .keys()
            .map(String::as_str)
            .filter(|k| *k != name && self.downstream(k).contains(name))
            .collect()
    }

    /// Are two nodes related: equal, one upstream of the other, or sharing
    /// an upstream node?
    pub fn related(&self, a: &str, b: &str) -> bool {
        if a == b || self.downstream(a).contains(b) || self.downstream(b).contains(a) {
            return true;
        }
        let ua = self.upstream(a);
        self.upstream(b).iter().any(|x| ua.contains(x))
    }

    /// The nearest node upstream of every node given (fewest downstream
    /// nodes wins), if any.
    pub fn common_upstream(&self, names: &[&str]) -> Option<String> {
        let mut sets = names.iter().map(|n| self.upstream(n));
        let first = sets.next()?;
        let common: BTreeSet<&str> =
            sets.fold(first, |acc, s| acc.intersection(&s).copied().collect());
        common
            .into_iter()
            .min_by_key(|c| (self.downstream(c).len(), *c))
            .map(str::to_string)
    }
}

/// Groups events into incidents.
#[derive(Debug, Clone)]
pub struct IncidentGrouper {
    /// Events join an incident whose last event is at most this old.
    pub window_ms: i64,
    open: Vec<Incident>,
}

impl IncidentGrouper {
    /// A grouper with this window.
    pub fn new(window_ms: i64) -> IncidentGrouper {
        IncidentGrouper {
            window_ms: window_ms.max(0),
            open: Vec::new(),
        }
    }

    /// The open incidents.
    pub fn open(&self) -> &[Incident] {
        &self.open
    }

    /// Close incidents with no event for a whole window; returns them.
    pub fn close_stale(&mut self, now_ms: i64) -> Vec<Incident> {
        let window = self.window_ms;
        let (stale, keep): (Vec<Incident>, Vec<Incident>) = self
            .open
            .drain(..)
            .partition(|i| now_ms.saturating_sub(i.last_ms) > window);
        self.open = keep;
        stale
            .into_iter()
            .map(|mut i| {
                i.closed = true;
                i
            })
            .collect()
    }

    /// Add an event; returns the incident it is now part of.
    pub fn ingest(&mut self, map: &DependencyMap, e: &Event) -> &Incident {
        let node = map.node_for(e).map(str::to_string);
        let window = self.window_ms;
        let found = self.open.iter().position(|inc| {
            inc.device == e.device
                && e.time_ms.saturating_sub(inc.last_ms) <= window
                && inc.last_ms.saturating_sub(e.time_ms) <= window
                && inc.events.iter().any(|ie| {
                    ie.fingerprint == e.fingerprint
                        || match (&node, &ie.node) {
                            (Some(a), Some(b)) => map.related(a, b),
                            _ => false,
                        }
                })
        });
        let idx = match found {
            Some(i) => {
                add_event(&mut self.open[i], map, e, node);
                i
            }
            None => {
                if self.open.len() >= MAX_OPEN {
                    // Drop the stalest; it is simply no longer grouped into.
                    if let Some((oldest, _)) =
                        self.open.iter().enumerate().min_by_key(|(_, i)| i.last_ms)
                    {
                        self.open.remove(oldest);
                    }
                }
                self.open.push(new_incident(e, node));
                self.open.len() - 1
            }
        };
        &self.open[idx]
    }
}

fn ie_of(e: &Event, node: Option<String>) -> IncidentEvent {
    IncidentEvent {
        fingerprint: e.fingerprint.clone(),
        node,
        first_ms: e.time_ms,
        last_ms: e.time_ms,
        count: e.count,
        message: e.message.clone(),
        unit: e.unit.clone(),
    }
}

fn new_incident(e: &Event, node: Option<String>) -> Incident {
    Incident {
        v: INCIDENT_V,
        id: hash::id("inc-", &[&e.device, &e.fingerprint, &e.time_ms.to_string()]),
        device: e.device.clone(),
        opened_ms: e.time_ms,
        last_ms: e.time_ms,
        cause: Cause {
            fingerprint: e.fingerprint.clone(),
            node: node.clone(),
            message: e.message.clone(),
            suspect: None,
        },
        severity: e.severity,
        count: e.count,
        events: vec![ie_of(e, node)],
        closed: false,
    }
}

fn add_event(inc: &mut Incident, map: &DependencyMap, e: &Event, node: Option<String>) {
    inc.last_ms = inc.last_ms.max(e.time_ms);
    inc.opened_ms = inc.opened_ms.min(e.time_ms);
    inc.count = inc.count.saturating_add(e.count);
    inc.severity = inc.severity.max(e.severity);
    if let Some(ie) = inc
        .events
        .iter_mut()
        .find(|ie| ie.fingerprint == e.fingerprint)
    {
        ie.count = ie.count.saturating_add(e.count);
        ie.first_ms = ie.first_ms.min(e.time_ms);
        ie.last_ms = ie.last_ms.max(e.time_ms);
    } else if inc.events.len() < MAX_EVENTS_PER_INCIDENT {
        inc.events.push(ie_of(e, node));
    }
    recompute_cause(inc, map);
}

/// The cause is the event whose node is upstream of the most other event
/// nodes; ties go to the earliest event. When no event is upstream of
/// another, the shared upstream node is named as the suspect.
fn recompute_cause(inc: &mut Incident, map: &DependencyMap) {
    let nodes: Vec<&str> = inc
        .events
        .iter()
        .filter_map(|ie| ie.node.as_deref())
        .collect();
    let score = |ie: &IncidentEvent| -> usize {
        match &ie.node {
            None => 0,
            Some(n) => {
                let down = map.downstream(n);
                nodes.iter().filter(|x| down.contains(**x)).count()
            }
        }
    };
    let best = inc
        .events
        .iter()
        .max_by(|a, b| score(a).cmp(&score(b)).then(b.first_ms.cmp(&a.first_ms)));
    if let Some(b) = best {
        let any_upstream = score(b) > 0;
        let distinct: BTreeSet<&str> = nodes.iter().copied().collect();
        let suspect = if !any_upstream && distinct.len() > 1 {
            let v: Vec<&str> = distinct.into_iter().collect();
            map.common_upstream(&v)
        } else {
            None
        };
        inc.cause = Cause {
            fingerprint: b.fingerprint.clone(),
            node: b.node.clone(),
            message: b.message.clone(),
            suspect,
        };
    }
}
