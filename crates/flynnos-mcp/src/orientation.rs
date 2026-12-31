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
/// The window the one-line score reads (7d).
const SCORE_WINDOW: usize = 1;

/// The meter the cold-start exam records its score on (`flynnos-exam`).
pub const EXAM_METER: &str = "orient-exam";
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

/// The one-line score for a screen (FT-195): the newest exam reading with its
/// date and the 7d orient-first rate, each `n/a` when there is nothing real
/// to show and `partial` when the window is not whole. Nothing is invented.
pub(crate) fn score_line(
    exam: Option<(f64, &str)>,
    oriented: u64,
    cold: u64,
    partial: bool,
) -> String {
    let exam = match exam {
        Some((n, date)) => format!("{n}/{EXAM_OUT_OF} ({date})"),
        None => "n/a (never run)".to_owned(),
    };
    let rate = match (pct(oriented, oriented + cold), partial) {
        (None, _) => "n/a".to_owned(),
        (Some(_), false) => pct_text(oriented, oriented + cold),
        (Some(r), true) => format!(
            "{:.0}% ({oriented} of {}, partial)",
            r * 100.0,
            oriented + cold
        ),
    };
    format!("orient exam {exam} | orient-first 7d {rate}")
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
        let unacked = sx.unacked(now);
        let cov = sx.coverage();
        // a window that starts before what was recorded is partial; gate
        // numbers need the (later) day gate recording began
        let partial = |from: i64| cov.reach_ms.is_none_or(|r| from < r);
        let gate_known = |from: i64| cov.gate_since_ms.is_some_and(|g| from >= g);

        let mut windows = serde_json::Map::new();
        for (i, (name, len)) in WINDOWS.iter().enumerate() {
            let w = &wins[i];
            let c = facts.checkpoints[i];
            windows.insert(
                (*name).to_owned(),
                json!({
                    "from_ms": now - len,
                    "partial": partial(now - len),
                    "orient_first": {
                        "rate": w.orient_first_rate(),
                        "oriented": w.oriented_writers,
                        "cold": w.cold_agents,
                        "cold_writes": w.cold_writes,
                        "read_only_starts": w.read_only_starts,
                        "sessions_started": w.oriented_starts,
                    },
                    "gate": if gate_known(now - len) {
                        json!({"refused": w.gate_refused, "warned": w.gate_warned})
                    } else {
                        json!({"refused": null, "warned": null})
                    },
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
                   "date": self.cfg.time_zone.date(t),
                   "age_s": (now - t).max(0) / 1000})
        });
        // the one-line score (FT-195): the 7d window, as reported above
        let (score_name, score_len) = WINDOWS[SCORE_WINDOW];
        let sw = &wins[SCORE_WINDOW];
        let score_partial = partial(now - score_len);
        let exam_date = facts.exam.map(|(_, t)| self.cfg.time_zone.date(t));
        let score = json!({
            "line": score_line(
                facts.exam.zip(exam_date.as_deref()).map(|((n, _), d)| (n, d)),
                sw.oriented_writers,
                sw.cold_agents,
                score_partial,
            ),
            "exam": exam,
            "orient_first": {
                "window": score_name,
                "rate": sw.orient_first_rate(),
                "oriented": sw.oriented_writers,
                "cold": sw.cold_agents,
                "partial": score_partial,
            },
        });

        // the compact line (Portal, brief health)
        let (name, len) = WINDOWS[LINE_WINDOW];
        let w = &wins[LINE_WINDOW];
        let part = if partial(now - len) { " (partial)" } else { "" };
        let gate_text = if gate_known(now - len) {
            w.gate_refused.to_string()
        } else {
            "n/a".to_owned()
        };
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
            "orientation {name}{part}: orient-first {} | gate refused {gate_text} | ack {ack} | open loops {loops} | mechanical checkpoints {} | exam {exam_text}",
            pct_text(w.oriented_writers, w.oriented_writers + w.cold_agents),
            pct_text(c.mechanical, c.mechanical + c.written),
        );

        json!({
            "enabled": true,
            "v": FORMAT,
            "now_ms": now,
            "line": line,
            "line_window": name,
            "score": score,
            "windows": windows,
            "open_loops": open_loops,
            "retractions_unacked": {
                "n": unacked.live,
                "oldest_s": unacked.live_oldest_ms.map(|a| a / 1000),
                "ended_sessions_n": unacked.ended,
            },
            "exam": exam,
            "recording_since_ms": cov.reach_ms,
            "gate_since_ms": cov.gate_since_ms,
            "capped": cov.capped,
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
        "orient_first": "oriented / (oriented + cold), both counted as distinct starts in the window. oriented = sessions the agent's own brief started that made their first gated write (plan, apply, comment, claim) in the window; cold = distinct agents that sent at least one gated write with no session handle at all, however many such writes (cold_writes is the raw count). null when both are 0. Read-only starts (a brief-started session with no write in the window) are counted on neither side, in read_only_starts. A session minted by a gate refusal's briefing is not oriented (refusal_sessions), and neither are unknown- or foreign-handle writes. One agent name is one cold unit per window however many sessions it runs. Lines older than FT-193 cannot say which sessions a refusal started, and a session's first write is logged exactly only from this version; before that it is the first logged write.",
        "gate": "refused and warned: gate verdicts on gated writes, from the g lines of the sextant day files. null for a window that starts before gate_since_ms (when gate recording began); the numbers are complete from there.",
        "partial": "true on a window that starts before recording_since_ms (the oldest line the sextant has, or, when capped, the oldest event still held): the sextant-derived numbers in it (orient_first, gate, rebriefs, retraction_ack) cover only part of the window. capped: the in-memory event cap (50000) dropped older events. Checkpoints, open loops and the exam come from the chain and are never partial.",
        "unknown_handle_writes": "gated writes with a session handle the server does not know (pruned, restored or mistyped); foreign_handle_writes: another agent's handle. Neither is in orient_first.",
        "rebriefs": "explicit brief calls on a session that had already been briefed, by any cause (Flynn typing orient, a compaction, the agent's own choice). Not the orient word count.",
        "retraction_ack": "n, median and max seconds from a safety or behavioural retraction being delivered to its acknowledgement, for those acknowledged in the window (lower median). retractions_unacked counts the open ones on sessions still in use (last call under 24 h) and the age of the oldest; ended_sessions_n counts open ones on ended sessions, which nobody can acknowledge any more.",
        "checkpoints": "checkpoint records created in the window: mechanical (by_kind mechanical, written by the quiet-session sweep) and written (any other). mechanical_share = mechanical / (mechanical + written); null when none. Handoffs are not checkpoints here.",
        "open_loops": "open loop records (state open, not closed or voided) now: count, and oldest and median age in days (from when each was created).",
        "score": "score.line is one line for a screen: the newest exam reading with its home-zone date, and the 7d orient-first rate, exactly as reported in this registry: n/a with nothing to count, (partial) when the 7d window is not whole, never a number that is not there. score.exam and score.orient_first carry the same values as fields.",
        "exam": "the newest uncorrected reading of the orient-exam meter (flynnos-exam), a score out of 5; null when the exam never recorded one.",
        "windows": "24h, 7d and 30d back from now; the sextant counts from the day files of the last retention_days (default 90); older ones are not counted (archived, or deleted when sextant.archive is false)."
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
    fn score_line_never_invents_a_number() {
        assert_eq!(
            score_line(Some((4.0, "2026-12-09")), 6, 1, false),
            "orient exam 4/5 (2026-12-09) | orient-first 7d 86% (6 of 7)"
        );
        assert_eq!(
            score_line(Some((3.0, "2026-12-01")), 1, 1, true),
            "orient exam 3/5 (2026-12-01) | orient-first 7d 50% (1 of 2, partial)"
        );
        assert_eq!(
            score_line(None, 0, 0, true),
            "orient exam n/a (never run) | orient-first 7d n/a"
        );
    }

    #[test]
    fn rates_are_null_with_nothing_to_count() {
        assert_eq!(pct(0, 0), None);
        assert_eq!(pct(1, 3), Some(0.333));
        assert_eq!(pct_text(0, 0), "n/a");
        assert_eq!(pct_text(6, 7), "86% (6 of 7)");
    }
}
