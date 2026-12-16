//! The warn-mode scorecard (design v2 section 5): every would-have can be
//! marked **agreed** (a person or Claude later did the same fix), **wrong**
//! (it would have acted but should not have) or **noise** (nobody needed
//! it); **missed** marks an incident Kora had no plan for. A daily summary
//! is computed from the would-haves and the newest mark of each, per home
//! time zone day, and feeds the two-week review (FT-789).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::model::{MAX_NOTE, Mark, Verdict};
use crate::{Kora, lock};

/// The longest `by` name kept.
pub const MAX_BY: usize = 64;

impl Kora {
    /// Mark a would-have (or, for `missed`, an incident) in namespace `ns`
    /// (`real` or `lab`). The newest mark for a target wins.
    pub fn mark(
        &self,
        ns: &str,
        target: &str,
        verdict: Verdict,
        note: &str,
        by: &str,
        now_ms: i64,
    ) -> Result<Mark, String> {
        let target = target.trim();
        if target.is_empty()
            || target.len() > 64
            || !target
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("name a would-have id (wh-...) or an incident id".into());
        }
        let mut g = lock(&self.inner);
        let eng = match ns {
            crate::model::REAL => &mut g.real,
            crate::model::LAB => &mut g.lab,
            _ => return Err("ns is real or lab".into()),
        };
        let known_wh = eng.would_have(target).is_some();
        let known_inc = eng.incident(target).is_some();
        match verdict {
            Verdict::Missed if !known_inc && !known_wh => {
                return Err(format!("no incident or would-have {target} in {ns}"));
            }
            Verdict::Agreed | Verdict::Wrong | Verdict::Noise if !known_wh => {
                return Err(format!("no would-have {target} in {ns}"));
            }
            _ => {}
        }
        let m = Mark {
            ns: ns.to_string(),
            target: target.to_string(),
            verdict,
            by: crate::enrol_safe(by, MAX_BY),
            at_ms: now_ms,
            note: crate::enrol_safe(note, MAX_NOTE),
        };
        eng.add_mark(m.clone())?;
        Ok(m)
    }

    /// The scorecard for `ns`: one row per day (newest first, at most
    /// `days`), totals, and per playbook. Lab adds the Proving Ground
    /// results.
    pub fn scorecard(&self, ns: &str, days: usize) -> Value {
        let g = lock(&self.inner);
        let eng = if ns == crate::model::LAB {
            &g.lab
        } else {
            &g.real
        };
        let marks = eng.marks();
        #[derive(Default, Clone)]
        struct Row {
            would_haves: u64,
            agreed: u64,
            wrong: u64,
            noise: u64,
            missed: u64,
            unscored: u64,
        }
        impl Row {
            fn add(&mut self, v: Option<Verdict>) {
                self.would_haves += 1;
                match v {
                    Some(Verdict::Agreed) => self.agreed += 1,
                    Some(Verdict::Wrong) => self.wrong += 1,
                    Some(Verdict::Noise) => self.noise += 1,
                    Some(Verdict::Missed) => self.missed += 1,
                    None => self.unscored += 1,
                }
            }
            fn json(&self) -> Value {
                json!({"would_haves": self.would_haves, "agreed": self.agreed, "wrong": self.wrong,
                       "noise": self.noise, "missed": self.missed, "unscored": self.unscored})
            }
        }
        let mut by_day: BTreeMap<String, Row> = BTreeMap::new();
        let mut by_pb: BTreeMap<String, Row> = BTreeMap::new();
        let mut total = Row::default();
        for w in eng.would_haves() {
            let v = marks.get(&w.plan.id).map(|m| m.verdict);
            let day = (self.day)(w.plan.at_ms);
            by_day.entry(day).or_default().add(v);
            by_pb.entry(w.plan.playbook.clone()).or_default().add(v);
            total.add(v);
        }
        // missed marks on incidents count on the day they were marked
        for m in marks.values() {
            if m.verdict == Verdict::Missed && eng.would_have(&m.target).is_none() {
                let day = (self.day)(m.at_ms);
                by_day.entry(day).or_default().missed += 1;
                total.missed += 1;
            }
        }
        let daily: Vec<Value> = by_day
            .iter()
            .rev()
            .take(days)
            .map(|(d, r)| {
                let mut v = r.json();
                v["day"] = json!(d);
                v
            })
            .collect();
        let playbooks: Vec<Value> = by_pb
            .iter()
            .map(|(p, r)| {
                let mut v = r.json();
                v["playbook"] = json!(p);
                // the evidence Flynn needs to move one to enforce
                v["enforce_evidence"] = json!(r.agreed > 0 && r.wrong == 0);
                v
            })
            .collect();
        let mut out = json!({
            "ns": ns,
            "mode": "warn",
            "totals": total.json(),
            "daily": daily,
            "playbooks": playbooks,
            "verdicts": Verdict::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
            "review": "FT-789",
        });
        if ns == crate::model::LAB {
            out["lab"] = crate::lab::summary(&g.lab_results);
        }
        out
    }
}
