//! The dry-run report Flynn skims (spec 8.4): totals on top, the rules table
//! next, a short "look at these" list, the round trip, then the appendix.
//! The file goes to the private clone; [`Report::summary_json`] is what is
//! printed to the terminal and holds counts only.

use crate::convert::{Blocker, Group};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Format version of the printed summary (P11).
pub const SUMMARY_FORMAT: &str = "import/1";
/// Lines of the "look at these" list shown on the first page.
pub const LOOK_MAX: usize = 20;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub new: usize,
    pub same: usize,
    pub updated: usize,
    pub conflicts: usize,
    pub warnings: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleLine {
    pub id: String,
    pub code: String,
    pub strength: String,
    pub scope: String,
    pub text: String,
    pub decisions: String,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub date: String,
    pub dry_run: bool,
    pub totals: BTreeMap<Group, Totals>,
    pub rules: Vec<RuleLine>,
    /// (file, code, first line)
    pub instrs: Vec<(String, String, String)>,
    pub conflicts: Vec<String>,
    pub look: Vec<String>,
    pub blockers: Vec<Blocker>,
    pub plan_problems: Vec<String>,
    /// (what, verdict)
    pub roundtrip: Vec<(String, String)>,
    /// (key, id or "new", title, action)
    pub appendix: Vec<(String, String, String, &'static str)>,
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}

impl Report {
    /// Every line of the "look at these" list, in order.
    pub fn look_lines(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        v.extend(
            self.blockers
                .iter()
                .map(|b| format!("BLOCKER {}: {}", b.at, b.what)),
        );
        v.extend(self.conflicts.iter().map(|c| format!("conflict: {c}")));
        v.extend(
            self.plan_problems
                .iter()
                .map(|p| format!("server check: {p}")),
        );
        v.extend(self.look.iter().cloned());
        v
    }

    pub fn conflict_count(&self) -> usize {
        self.totals.values().map(|t| t.conflicts).sum()
    }

    pub fn render(&self) -> String {
        let mut o = String::new();
        let kind = if self.dry_run { "dry run" } else { "import" };
        o.push_str(&format!("# Import report {} ({kind})\n\n", self.date));
        o.push_str("## 1. Totals\n\n| source | new | unchanged | updated | conflicts | warnings |\n|---|---|---|---|---|---|\n");
        for g in Group::ALL {
            let t = self.totals.get(&g).copied().unwrap_or_default();
            o.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                g.label(),
                t.new,
                t.same,
                t.updated,
                t.conflicts,
                t.warnings
            ));
        }
        o.push_str("\n## 2. Rules to confirm\n\nSafety first. This is the only part that needs the owner.\n\n");
        o.push_str("| id | code | strength | scope | text | source decisions |\n|---|---|---|---|---|---|\n");
        for r in &self.rules {
            o.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                cell(&r.id),
                cell(&r.code),
                cell(&r.strength),
                cell(&r.scope),
                cell(&r.text),
                cell(&r.decisions)
            ));
        }
        o.push_str("\nInstruction sections being chained:\n\n| file | code | first line |\n|---|---|---|\n");
        for (f, c, l) in &self.instrs {
            o.push_str(&format!("| {} | {} | {} |\n", cell(f), cell(c), cell(l)));
        }
        let look = self.look_lines();
        o.push_str("\n## 3. Look at these\n\n");
        if look.is_empty() {
            o.push_str("Nothing.\n");
        }
        for l in look.iter().take(LOOK_MAX) {
            o.push_str(&format!("- {}\n", l.replace('\n', " ")));
        }
        if look.len() > LOOK_MAX {
            o.push_str(&format!(
                "- ...and {} more (all of them are in the appendix)\n",
                look.len() - LOOK_MAX
            ));
        }
        o.push_str("\n## 4. Round trip\n\n| what | verdict |\n|---|---|\n");
        for (w, v) in &self.roundtrip {
            o.push_str(&format!("| {} | {} |\n", cell(w), cell(v)));
        }
        o.push_str("\n## Appendix A. Every planned record\n\n| key | id | action | title |\n|---|---|---|---|\n");
        for (k, id, t, a) in &self.appendix {
            o.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                cell(k),
                cell(id),
                a,
                cell(t)
            ));
        }
        if look.len() > LOOK_MAX {
            o.push_str("\n## Appendix B. All look-at lines\n\n");
            for l in &look {
                o.push_str(&format!("- {}\n", l.replace('\n', " ")));
            }
        }
        o
    }

    /// Counts only: safe for a terminal or a log.
    pub fn summary_json(&self) -> Value {
        let mut t = serde_json::Map::new();
        for g in Group::ALL {
            let x = self.totals.get(&g).copied().unwrap_or_default();
            t.insert(
                format!("{g:?}"),
                json!({"new": x.new, "same": x.same, "updated": x.updated,
                       "conflicts": x.conflicts, "warnings": x.warnings}),
            );
        }
        json!({
            "format": SUMMARY_FORMAT,
            "dry_run": self.dry_run,
            "totals": t,
            "rules": self.rules.len(),
            "look": self.look_lines().len(),
            "blockers": self.blockers.len(),
            "plan_problems": self.plan_problems.len(),
            "roundtrip_content_diffs": self.roundtrip.iter().filter(|(_, v)| v.starts_with("content")).count(),
        })
    }
}
