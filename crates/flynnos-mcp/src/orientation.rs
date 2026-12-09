//! `get @orientation` (Stage 7, FT-193): the orientation counters, read-only,
//! each with the window it covers and how it is worked out.
//!
//! Every number comes from data the server already holds: the sextant's
//! event log (sessions, gate verdicts, retraction steps, see
//! [`flynnos_sextant::orient`]) and the records on the chain (open loops,
//! checkpoints, the exam reading). A counter with nothing to count is `null`,
//! never 0% or 100%. What the server cannot see is listed under
//! `not_measured` instead of being guessed.

use crate::core::Core;
use flynnos_sextant::orient::WindowStats;
use serde_json::{Value, json};

const MIN_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MIN_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

/// The registry behind `get {"ids":["@orientation"]}`.
pub const REGISTRY: &str = "@orientation";

/// The registry's format version (also its GEM spec version).
pub const FORMAT: u32 = 1;

/// The windows, as `(name, length in ms)`. The compact `line` uses the
/// second.
const WINDOWS: [(&str, i64); 3] = [("24h", DAY_MS), ("7d", 7 * DAY_MS), ("30d", 30 * DAY_MS)];
const LINE_WINDOW: usize = 1;

/// The meter the cold-start exam records its score on (`flynnos-exam`).
pub const EXAM_METER: &str = "orient_exam";
/// The exam is five questions, a point each (`flynnos-exam` `KEYS`).
const EXAM_OUT_OF: u64 = 5;

/// A duration as one short unit: `45s`, `4m`, `3h`, `12d`.
pub(crate) fn short(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < MIN_MS {
        format!("{}s", ms / 1000)
    } else if ms < HOUR_MS {
        format!("{}m", ms / MIN_MS)
    } else if ms < DAY_MS {
        format!("{}h", ms / HOUR_MS)
    } else {
        format!("{}d", ms / DAY_MS)
    }
}

fn pct(n: u64, d: u64) -> Option<f64> {
    (d > 0).then(|| (n as f64 / d as f64 * 1000.0).round() / 1000.0)
}

fn pct_text(n: u64, d: u64) -> String {
    match pct(n, d) {
        Some(r) => format!("{:.0}% ({n} of {d})", r * 100.0),
        None => "n/a".to_owned(),
    }
}

/// The record counters of one window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CheckpointCount {
    pub mechanical: u64,
    pub written: u64,
}

/// What the chain says: open loops (as ages in ms, ascending), checkpoints
/// created per window, and the newest exam reading.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ChainFacts {
    pub loop_ages_ms: Vec<i64>,
    pub checkpoints: Vec<CheckpointCount>,
    pub exam: Option<(f64, i64)>,
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    fn chain_facts(&self, now: i64) -> ChainFacts {
        use flynnos_records::kinds::{CHECKPOINT, OPEN_LOOP};
        self.store.read(|v, _| {
            let mut f = ChainFacts {
                checkpoints: vec![CheckpointCount::default(); WINDOWS.len()],
                ..ChainFacts::default()
            };
            let mut corrected = std::collections::BTreeSet::new();
            for it in v.items.values().filter(|it| !it.voided) {
                match it.kind.as_str() {
                    OPEN_LOOP if it.closed.is_none() => {
                        let open = matches!(
                            it.fields.get("state").and_then(Value::as_str),
                            None | Some("open")
                        );
                        if open {
                            f.loop_ages_ms.push((now - it.created.t).max(0));
                        }
                    }
                    CHECKPOINT => {
                        let mech =
                            it.fields.get("by_kind").and_then(Value::as_str) == Some("mechanical");
                        for (i, (_, len)) in WINDOWS.iter().enumerate() {
                            if it.created.t >= now - len {
                                let c = &mut f.checkpoints[i];
                                if mech {
                                    c.mechanical += 1;
                                } else {
                                    c.written += 1;
                                }
                            }
                        }
                    }
                    "reading" => {
                        if let Some(c) = it.fields.get("corrects").and_then(Value::as_str) {
                            corrected.insert(c.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            f.loop_ages_ms.sort_unstable();
            // newest uncorrected exam reading with a number value, by id
            for it in v
                .items
                .values()
                .filter(|it| !it.voided && it.kind == "reading")
            {
                let id = flynnos_items::ids::display(it.id);
                if it.fields.get("meter").and_then(Value::as_str) == Some(EXAM_METER)
                    && !corrected.contains(&id)
                    && let Some(n) = it.fields.get("value").and_then(Value::as_f64)
                {
                    f.exam = Some((n, it.created.t));
                }
            }
            f
        })
    }

    /// `get @orientation`. With no sextant on this core `enabled` is false and
    /// nothing is counted.
    pub(crate) fn orientation_registry(&self) -> Value {
        let Some(sx) = self.sextant.as_ref() else {
            return json!({"enabled": false, "v": FORMAT});
        };
        let now = self.store.read(|_, now| now);
        let facts = self.chain_facts(now);
        let wins: Vec<WindowStats> = WINDOWS
            .iter()
            .map(|(_, len)| sx.window(now - len))
            .collect();
        let (unacked, unacked_oldest) = sx.unacked(now);
        let reach = sx.events_reach();

        let mut windows = serde_json::Map::new();
        for (i, (name, len)) in WINDOWS.iter().enumerate() {
            let w = &wins[i];
            let c = facts.checkpoints[i];
            windows.insert(
                (*name).to_owned(),
                json!({
                    "from_ms": now - len,
                    "orient_first": {
                        "rate": w.orient_first_rate(),
                        "oriented": w.oriented_starts,
                        "unoriented": w.unoriented_writes,
                    },
                    "gate": {"refused": w.gate_refused, "warned": w.gate_warned},
                    "refusal_sessions": w.gate_mints,
                    "unknown_handle_writes": w.unknown_handle_writes,
                    "foreign_handle_writes": w.foreign_handle_writes,
                    "rebriefs": w.rebriefs,
                    "retraction_ack": {
                        "n": w.ack_latencies_ms.len(),
                        "median_s": w.ack_median_ms().map(|m| m / 1000),
                        "max_s": w.ack_max_ms().map(|m| m / 1000),
                    },
                    "checkpoints": {
                        "mechanical": c.mechanical,
                        "written": c.written,
                        "mechanical_share": pct(c.mechanical, c.mechanical + c.written),
                    },
                }),
            );
        }
        let ages = &facts.loop_ages_ms;
        let open_loops = json!({
            "open": ages.len(),
            "oldest_days": ages.last().map(|a| a / DAY_MS),
            "median_days": (!ages.is_empty()).then(|| ages[(ages.len() - 1) / 2] / DAY_MS),
            "oldest_s": ages.last().map(|a| a / 1000),
            "median_s": (!ages.is_empty()).then(|| ages[(ages.len() - 1) / 2] / 1000),
        });
        let exam = facts.exam.map(|(n, t)| {
            json!({"score": n, "out_of": EXAM_OUT_OF, "meter": EXAM_METER, "at_ms": t,
                   "age_s": (now - t).max(0) / 1000})
        });

        // the compact line (Portal, brief health)
        let (name, _) = WINDOWS[LINE_WINDOW];
        let w = &wins[LINE_WINDOW];
        let c = facts.checkpoints[LINE_WINDOW];
        let ack = match w.ack_median_ms() {
            Some(m) => format!("{} (n={})", short(m), w.ack_latencies_ms.len()),
            None => "n/a".to_owned(),
        };
        let loops = match ages.last() {
            Some(a) => format!("{} open, oldest {}", ages.len(), short(*a)),
            None => "0 open".to_owned(),
        };
        let exam_text = match facts.exam {
            Some((n, _)) => format!("{n}/{EXAM_OUT_OF}"),
            None => "n/a".to_owned(),
        };
        let line = format!(
            "orientation {name}: orient-first {} | gate refused {} | ack {ack} | open loops {loops} | mechanical checkpoints {} | exam {exam_text}",
            pct_text(w.oriented_starts, w.oriented_starts + w.unoriented_writes),
            w.gate_refused,
            pct_text(c.mechanical, c.mechanical + c.written),
        );

        json!({
            "enabled": true,
            "v": FORMAT,
            "now_ms": now,
            "line": line,
            "line_window": name,
            "windows": windows,
            "open_loops": open_loops,
            "retractions_unacked": {"n": unacked, "oldest_s": unacked_oldest.map(|a| a / 1000)},
            "exam": exam,
            "recording_since_ms": reach,
            "how": how(),
            "not_measured": [
                {"counter": "orient_word",
                 "why": "the word Flynn types goes to the model in chat, not to a tool; the server never sees it. rebriefs counts briefs after a session's first, any cause, and is not that count"},
                {"counter": "lie_detector_hits",
                 "why": "no mechanism flags a claim contradicted by the chain; reconcile.check only reports a cited reference as stale"}
            ],
        })
    }
}

fn how() -> Value {
    json!({
        "orient_first": "oriented / (oriented + unoriented). oriented = sessions minted by the agent's own brief call in the window; unoriented = gated writes (plan, apply, comment, claim) that arrived with no session handle at all. null when both are 0. A session minted by a gate refusal's briefing is not oriented (it is counted under refusal_sessions); lines written before FT-193 cannot say which sessions a refusal minted and count them as oriented.",
        "gate": "refused and warned: gate verdicts on gated writes, from the g lines of the sextant day files. Counted from the day this version first ran.",
        "unknown_handle_writes": "gated writes with a session handle the server does not know (pruned, restored or mistyped); foreign_handle_writes: another agent's handle. Neither is in orient_first.",
        "rebriefs": "explicit brief calls on a session that had already been briefed, by any cause (Flynn typing orient, a compaction, the agent's own choice). Not the orient word count.",
        "retraction_ack": "n, median and max seconds from a safety or behavioural retraction being delivered to its acknowledgement, for those acknowledged in the window (lower median). retractions_unacked is the open ones now and the age of the oldest.",
        "checkpoints": "checkpoint records created in the window: mechanical (by_kind mechanical, written by the quiet-session sweep) and written (any other). mechanical_share = mechanical / (mechanical + written); null when none. Handoffs are not checkpoints here.",
        "open_loops": "open loop records (state open, not closed or voided) now: count, and oldest and median age in days (from when each was created).",
        "exam": "the newest uncorrected reading of the orient_exam meter (flynnos-exam), a score out of 5; null when the exam never recorded one.",
        "windows": "24h, 7d and 30d back from now; the sextant keeps its day files for retention_days (default 90), so a window never reaches back further than recording_since_ms."
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_picks_one_unit() {
        assert_eq!(short(45_000), "45s");
        assert_eq!(short(4 * MIN_MS + 5), "4m");
        assert_eq!(short(3 * HOUR_MS), "3h");
        assert_eq!(short(12 * DAY_MS + 1), "12d");
        assert_eq!(short(-5), "0s");
    }

    #[test]
    fn rates_are_null_with_nothing_to_count() {
        assert_eq!(pct(0, 0), None);
        assert_eq!(pct(1, 3), Some(0.333));
        assert_eq!(pct_text(0, 0), "n/a");
        assert_eq!(pct_text(6, 7), "86% (6 of 7)");
    }
}
