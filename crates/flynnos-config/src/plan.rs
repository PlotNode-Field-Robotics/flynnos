//! The preview: what `flynnos apply` would change, line by line.
//!
//! The plan compares what the resolved `flynnos.toml` generates with what is
//! on disk now (parsed, so comments and layout never show up as changes).
//! Each changed line says what it needs: `LIVE` (nothing), `RELOAD` (reload
//! the view), `RESTART` (restart the service) or `NEEDS-YES` (the owner's yes).

use crate::model::{Component, Resolved, Table};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use toml::Value;

/// What a changed line needs before it takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Impact {
    Live,
    Reload,
    Restart,
    NeedsYes,
}

impl Impact {
    pub fn label(self) -> &'static str {
        match self {
            Impact::Live => "LIVE",
            Impact::Reload => "RELOAD",
            Impact::Restart => "RESTART",
            Impact::NeedsYes => "NEEDS-YES",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Removed,
    Changed,
}

/// One changed setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub component: &'static str,
    pub key: String,
    pub change: Change,
    pub old: Option<String>,
    pub new: Option<String>,
    pub impact: Impact,
}

/// One generated file: where it goes and whether it differs from what is there.
#[derive(Clone, Debug, PartialEq)]
pub struct FilePlan {
    pub component: &'static str,
    pub path: PathBuf,
    pub text: String,
    pub table: Table,
    /// Permissions of a file that does not exist yet (an existing one keeps its own).
    pub new_mode: u32,
    /// The file is there now but cannot be read as TOML.
    pub unreadable: bool,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub machine: String,
    pub files: Vec<FilePlan>,
    pub lines: Vec<Line>,
    /// First 16 hex digits of the SHA-256 over the machine, paths and content;
    /// `apply --expect HASH` applies exactly what was previewed.
    pub hash: String,
}

impl Plan {
    pub fn changed(&self) -> bool {
        self.files.iter().any(|f| f.changed)
    }

    pub fn needs_yes(&self) -> bool {
        self.lines.iter().any(|l| l.impact == Impact::NeedsYes)
    }

    /// The preview text.
    pub fn render(&self) -> String {
        let mut s = format!("machine {}  plan {}\n", self.machine, self.hash);
        for f in &self.files {
            if f.unreadable {
                s.push_str(&format!(
                    "  ! {} ({}) cannot be read as TOML and will be replaced\n",
                    f.component,
                    f.path.display()
                ));
            }
        }
        if self.lines.is_empty() {
            s.push_str("  no changes\n");
        }
        for l in &self.lines {
            let (mark, what) = match l.change {
                Change::Added => ("+", short(l.new.as_deref())),
                Change::Removed => ("-", short(l.old.as_deref())),
                Change::Changed => (
                    "~",
                    format!("{} -> {}", short(l.old.as_deref()), short(l.new.as_deref())),
                ),
            };
            s.push_str(&format!(
                "  {mark} {}.{} {what}  {}\n",
                l.component,
                l.key,
                l.impact.label()
            ));
        }
        s
    }
}

fn short(v: Option<&str>) -> String {
    let v = v.unwrap_or("");
    if v.chars().count() > 60 {
        format!("{}...", v.chars().take(57).collect::<String>())
    } else {
        v.to_string()
    }
}

/// How a rule finds its keys (in the generated file's own key names, such as
/// `remote.listen` or `device[ha].native.credential`).
#[derive(Clone, Copy, Debug)]
pub enum Match {
    Exact(&'static str),
    Prefix(&'static str),
    Suffix(&'static str),
}

impl Match {
    fn hits(self, key: &str) -> bool {
        match self {
            Match::Exact(k) => key == k,
            Match::Prefix(p) => key.starts_with(p),
            Match::Suffix(x) => key.ends_with(x),
        }
    }
}

/// THE table of what a changed key needs: the first rule that matches wins,
/// and a key no rule matches is RESTART (flynnosd.toml) or RELOAD (portal.toml).
/// Which changes need the owner's yes is decided here and nowhere else: moving
/// a line between `NeedsYes` and `Restart` or `Reload` is a one-line change.
///
/// Today (Flynn, AI-first): the owner's yes covers exposure through
/// `[service.remote]`, the name of a device credential, the data dir and the
/// store settings (a wrong `store.recovery` can lose records), and the
/// pop-up terminal's host (a full shell). Devices coming and going, their
/// doors and the PORTAL connectors are changes Claude may apply.
pub const RULES: &[(&str, Match, Impact)] = &[
    ("flynnosd", Match::Exact("data_dir"), Impact::NeedsYes),
    ("flynnosd", Match::Prefix("store."), Impact::NeedsYes),
    ("flynnosd", Match::Prefix("remote"), Impact::NeedsYes),
    ("flynnosd", Match::Suffix(".credential"), Impact::NeedsYes),
    (
        "portal",
        Match::Exact("portal.terminal.host"),
        Impact::NeedsYes,
    ),
    ("portal", Match::Prefix("connectors."), Impact::Reload),
    ("portal", Match::Prefix("portal."), Impact::Reload),
];

/// What a changed key needs.
pub fn impact(component: &str, key: &str) -> Impact {
    RULES
        .iter()
        .find(|(c, m, _)| *c == component && m.hits(key))
        .map_or_else(
            || {
                if component == "portal" {
                    Impact::Reload
                } else {
                    Impact::Restart
                }
            },
            |r| r.2,
        )
}

/// Flatten a table to `dotted.key -> value`. A list of tables is keyed by
/// the table's `id` or `client_id` (else its position): `device[ha].native.url`.
pub fn flatten(t: &Table) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    walk(&Value::Table(t.clone()), "", &mut out);
    out
}

fn walk(v: &Value, at: &str, out: &mut BTreeMap<String, String>) {
    match v {
        Value::Table(t) => {
            for (k, x) in t {
                let p = if at.is_empty() {
                    k.clone()
                } else {
                    format!("{at}.{k}")
                };
                walk(x, &p, out);
            }
        }
        Value::Array(a) if !a.is_empty() && a.iter().all(Value::is_table) => {
            for (i, x) in a.iter().enumerate() {
                let id = x
                    .get("id")
                    .or_else(|| x.get("client_id"))
                    .and_then(Value::as_str)
                    .map_or_else(|| i.to_string(), String::from);
                let p = format!("{at}[{id}]");
                out.insert(p.clone(), "(entry)".into());
                walk(x, &p, out);
            }
        }
        other => {
            out.insert(at.to_string(), other.to_string());
        }
    }
}

/// Where each component goes.
pub fn path_of<'a>(targets: &'a crate::apply::Targets, component: &str) -> &'a Path {
    match component {
        "flynnosd" => &targets.flynnosd,
        _ => &targets.portal,
    }
}

/// The lines that turn `old` into `new`.
pub fn diff(component: &'static str, old: &Table, new: &Table) -> Vec<Line> {
    let (a, b) = (flatten(old), flatten(new));
    // a value that looks like a secret is never shown, old (a hand edit may
    // hold one) or new
    let hide = |k: &str, v: &String| -> String {
        if crate::model::secret_key(k) || crate::model::secret_string(v.trim_matches('"')) {
            "(hidden)".to_string()
        } else {
            v.clone()
        }
    };
    let mut lines = Vec::new();
    for (k, nv) in &b {
        match a.get(k) {
            None => lines.push(Line {
                component,
                key: k.clone(),
                change: Change::Added,
                old: None,
                new: Some(hide(k, nv)),
                impact: impact(component, k),
            }),
            Some(ov) if ov != nv => lines.push(Line {
                component,
                key: k.clone(),
                change: Change::Changed,
                old: Some(hide(k, ov)),
                new: Some(hide(k, nv)),
                impact: impact(component, k),
            }),
            _ => {}
        }
    }
    for (k, ov) in &a {
        if !b.contains_key(k) {
            lines.push(Line {
                component,
                key: k.clone(),
                change: Change::Removed,
                old: Some(hide(k, ov)),
                new: None,
                impact: impact(component, k),
            });
        }
    }
    lines
}

/// Plan `resolved` against the files at `targets`.
pub fn make(resolved: &Resolved, targets: &crate::apply::Targets) -> Result<Plan, String> {
    plan_components(&resolved.machine, &resolved.components, targets)
}

pub(crate) fn plan_components(
    machine: &str,
    components: &[Component],
    targets: &crate::apply::Targets,
) -> Result<Plan, String> {
    let mut files = Vec::new();
    let mut lines = Vec::new();
    let mut h = Vec::new();
    h.extend_from_slice(machine.as_bytes());
    for c in components {
        let path = path_of(targets, c.name).to_path_buf();
        // Only "not there" means missing; any other read error stops the plan.
        let (old, unreadable, raw) = match std::fs::read(&path) {
            Ok(b) => match std::str::from_utf8(&b)
                .ok()
                .and_then(|t| t.parse::<Table>().ok())
            {
                Some(t) => (Some(t), false, b),
                None => (None, true, b),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, false, Vec::new()),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let base = old.clone().unwrap_or_default();
        let mut l = diff(c.name, &base, &c.table);
        // a missing file with an empty table still has to be written once
        let changed = unreadable || !l.is_empty() || old.is_none();
        lines.append(&mut l);
        h.extend_from_slice(c.name.as_bytes());
        h.extend_from_slice(path.to_string_lossy().as_bytes());
        h.extend_from_slice(toml::to_string(&c.table).unwrap_or_default().as_bytes());
        // what is on disk now is part of the plan: if it moves, the plan moves
        h.extend_from_slice(&disc_sha256::sha256(&raw));
        h.push(u8::from(old.is_none()));
        files.push(FilePlan {
            component: c.name,
            path,
            text: c.text.clone(),
            table: c.table.clone(),
            new_mode: if c.name == "flynnosd" { 0o644 } else { 0o600 },
            unreadable,
            changed,
        });
    }
    let hash: String = disc_sha256::sha256(&h)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(Plan {
        machine: machine.to_string(),
        files,
        lines,
        hash,
    })
}
