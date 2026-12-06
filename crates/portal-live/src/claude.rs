//! The Claude · Live panel (LIGHTCYCLE): what Claude is doing on ARCADE now.
//!
//! The feed is read with `get {ids:["@activity"]}` (the newest events, shape
//! only), turned back into `lightcycle` events, and drawn with the crate's own
//! pure views: [`lightcycle::view::reconstruct`] for the turn timeline (the
//! flight recorder) and [`lightcycle::view::aggregate`] for the switchboard
//! (one node per tool group). PORTAL's own polling calls are left out, so the
//! panel only ever shows other agents.
//!
//! Drawn as text: a circuit (CLAUDE and a node per group, with state glyphs)
//! above the flight recorder (one line per call). The graphic circuit of the
//! mockup comes with a canvas node in the view-model.

use crate::client::{LinkError, McpClient};
use crate::state::{Link, Shared};
use flynnos_ui_core::view::Line;
use flynnos_ui_core::{Body, Lens, PanelId, Role, Span};
use lightcycle::view::{CallSpan, CallState, GroupStats, aggregate, reconstruct};
use lightcycle::{CallId, Event, Kind, PlannedOp, TurnId};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Calls of the turn shown in the flight recorder (the newest).
const FLIGHT_LINES: usize = 10;

fn hex_id(s: &str, prefix: &str) -> Option<(u64, u64)> {
    let (e, n) = s.strip_prefix(prefix)?.split_once('.')?;
    Some((u64::from_str_radix(e, 16).ok()?, n.parse().ok()?))
}

fn op_shapes(v: &Value) -> Vec<PlannedOp> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|o| PlannedOp {
                    group: o["g"].as_str().unwrap_or("").into(),
                    op: o["o"].as_str().unwrap_or("").into(),
                    target: o["t"].as_str().unwrap_or("").into(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One JSON event back into a feed event, or None if it is not one.
fn event_of(j: &Value) -> Option<(Event, Option<String>)> {
    let (te, tn) = hex_id(j["turn"].as_str()?, "t-")?;
    let (ce, cn) = hex_id(j["call"].as_str()?, "c-")?;
    let s = |k: &str| crate::text::clean(j[k].as_str().unwrap_or(""));
    let agent = j["agent"]
        .as_str()
        .map(crate::text::clean)
        .filter(|a| !a.is_empty());
    let kind = match j["k"].as_str()? {
        "start" => Kind::CallStarted {
            server: "flynnos".into(),
            group: s("group"),
            tool: s("tool"),
            session: agent.clone().unwrap_or_default(),
        },
        "done" => Kind::CallFinished {
            ok: j["ok"].as_bool().unwrap_or(true),
            duration_ms: j["ms"].as_u64().unwrap_or(0),
            summary: s("summary"),
            result_bytes: j["bytes"].as_u64().unwrap_or(0),
        },
        "fail" => Kind::CallFailed {
            duration_ms: j["ms"].as_u64().unwrap_or(0),
            code: s("code"),
            message: s("message"),
        },
        "plan" => Kind::PlanReady {
            plan_id: s("plan_id"),
            ops: op_shapes(&j["ops"]),
            more_ops: j["more_ops"].as_u64().unwrap_or(0) as u32,
        },
        "apply" => Kind::ApplyResult {
            plan_id: j["plan_id"].as_str().map(crate::text::clean),
            applied_ops: j["applied"].as_u64().unwrap_or(0) as u32,
            items_touched: j["items"].as_u64().unwrap_or(0) as u32,
            receipt: j["receipt"].as_str().map(crate::text::clean),
            replayed: j["replayed"].as_bool().unwrap_or(false),
        },
        _ => return None,
    };
    Some((
        Event {
            epoch: j["epoch"].as_u64().unwrap_or(te),
            seq: j["seq"].as_u64()?,
            ts_ms: j["t"].as_u64()?,
            turn_id: TurnId::new(te, tn),
            call_id: CallId::new(ce, cn),
            kind,
        },
        agent,
    ))
}

/// What the panel draws, computed once per poll.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeView {
    /// The feed's own latest time (no Mac clock involved).
    pub now_ms: u64,
    pub turn: TurnId,
    /// The agent that made the latest turn's calls (names the hub).
    pub agent: Option<String>,
    pub calls: Vec<CallSpan>,
    pub plan_ops: Option<usize>,
    pub applied: Option<Option<String>>,
    pub apply_running: bool,
    pub first_ms: u64,
    pub last_ms: u64,
    /// Groups used in this turn.
    pub groups: Vec<GroupStats>,
    /// Groups seen in the window but not in this turn.
    pub idle: Vec<GroupStats>,
}

impl ClaudeView {
    /// From the `fields` of `@activity`; `None` when nobody but PORTAL has
    /// called in the window.
    pub fn parse(fields: &Value, hide_agent: &str) -> Option<ClaudeView> {
        let parsed: Vec<(Event, Option<String>)> = fields["events"]
            .as_array()?
            .iter()
            .filter_map(event_of)
            .collect();
        let now_ms = parsed.iter().map(|(e, _)| e.ts_ms).max()?;
        // Calls started by the agent to hide; their later events follow.
        let mut hidden: BTreeMap<CallId, bool> = BTreeMap::new();
        for (e, agent) in &parsed {
            if matches!(e.kind, Kind::CallStarted { .. }) {
                hidden.insert(e.call_id, agent.as_deref() == Some(hide_agent));
            }
        }
        // The agent of each call, from its start.
        let agents: BTreeMap<CallId, String> = parsed
            .iter()
            .filter(|(e, _)| matches!(e.kind, Kind::CallStarted { .. }))
            .filter_map(|(e, a)| a.clone().map(|a| (e.call_id, a)))
            .collect();
        let events: Vec<Event> = parsed
            .into_iter()
            .map(|(e, _)| e)
            .filter(|e| !hidden.get(&e.call_id).copied().unwrap_or(false))
            .collect();
        let latest = events.iter().max_by_key(|e| (e.ts_ms, e.seq))?;
        let turn = latest.turn_id;
        let agent = events
            .iter()
            .rev()
            .filter(|e| e.turn_id == turn)
            .find_map(|e| agents.get(&e.call_id).cloned());
        let line = reconstruct(&events, turn);
        let this: Vec<Event> = events
            .iter()
            .filter(|e| e.turn_id == turn)
            .cloned()
            .collect();
        let groups = aggregate(&this);
        let idle = aggregate(&events)
            .into_iter()
            .filter(|g| !groups.iter().any(|x| x.group == g.group))
            .collect();
        let apply_running = line
            .calls
            .iter()
            .any(|c| c.tool.as_deref() == Some("apply") && c.state == CallState::Running);
        Some(ClaudeView {
            now_ms,
            turn,
            agent,
            plan_ops: line.plans.last().map(|p| p.ops.len() + p.more_ops as usize),
            applied: line.applies.last().map(|a| a.receipt.clone()),
            apply_running,
            first_ms: line.first_ms.unwrap_or(now_ms),
            last_ms: line.last_ms.unwrap_or(now_ms),
            calls: line.calls,
            groups,
            idle,
        })
    }

    /// Is a call running right now?
    pub fn working(&self) -> bool {
        self.calls.iter().any(|c| c.state == CallState::Running)
    }
}

/// The poll job.
pub fn poll(client: &mut McpClient, shared: &Shared) -> Result<String, LinkError> {
    let r = client.call(
        "get",
        json!({"ids": ["@activity"], "max_bytes": 200_000}),
        Duration::from_secs(10),
    );
    match r {
        Ok(body) => {
            let fields = &body["items"][0]["fields"];
            let v = ClaudeView::parse(fields, "portal");
            let n = fields["events"].as_array().map_or(0, Vec::len);
            let d = format!("{n} events in the window");
            let started = fields["epoch"].as_u64().and_then(feed_started_ms);
            shared.update(|s| {
                s.claude_feed_started_ms = started;
                s.claude.set(v);
            });
            Ok(d)
        }
        Err(LinkError::Tool(code, msg)) if code == "not_found" => {
            let m = "this FlynnOS has no @activity yet (update flynnosd and flynnos-mcp on ARCADE)"
                .to_string();
            shared.update(|s| s.claude.fail(m.clone()));
            Err(LinkError::Tool(code, msg))
        }
        Err(e @ LinkError::Tool(..)) => {
            shared.update(|s| s.claude.fail(e.to_string()));
            Err(e)
        }
        Err(e) => Err(e),
    }
}

fn glyph(state: &CallState) -> (&'static str, Role) {
    match state {
        CallState::Ok => ("✓", Role::Accent),
        CallState::Running => ("◐", Role::Warn),
        CallState::Failed { .. } => ("✗", Role::Danger),
    }
}

fn ago(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else {
        format!("{}h ago", s / 3600)
    }
}

/// The wall-clock start of a feed from its boot epoch (milliseconds times
/// 1024, plus a counter). `None` for an epoch that is not a plausible time.
fn feed_started_ms(epoch: u64) -> Option<u64> {
    let ms = epoch / 1024;
    (ms > 1_000_000_000_000).then_some(ms)
}

/// HH:MM in the home zone (`FLYNNOS_TIME_ZONE`, else America/Phoenix).
fn home_hhmm(ms: u64) -> Option<String> {
    let name = std::env::var("FLYNNOS_TIME_ZONE").unwrap_or_else(|_| "America/Phoenix".into());
    let tz = jiff::tz::TimeZone::get(&name).unwrap_or(jiff::tz::TimeZone::UTC);
    let ts = jiff::Timestamp::from_millisecond(i64::try_from(ms).ok()?).ok()?;
    Some(ts.to_zoned_datetime(tz).strftime("%H:%M").to_string())
}

/// What the panel says when the feed holds nothing from any agent.
fn empty_text(started_ms: Option<u64>) -> String {
    match started_ms.and_then(home_hhmm) {
        Some(t) => format!("feed restarted at {t} · waiting for the first call"),
        None => "no Claude session yet · waiting for the first call".into(),
    }
}

const HUB_WIDTH: usize = 6;

/// The hub's label: the agent's name, upper case, padded or cut to the hub
/// width (`CLAUDE` when the feed names no agent).
fn hub_label(agent: Option<&str>) -> String {
    let name = agent.unwrap_or("claude").to_uppercase();
    let n = name.chars().count();
    if n > HUB_WIDTH {
        let mut t: String = name.chars().take(HUB_WIDTH - 1).collect();
        t.push('…');
        t
    } else {
        format!("{name:<HUB_WIDTH$}")
    }
}

/// The panel's lines.
pub fn lines(v: &ClaudeView) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();

    // Header: the turn and where the plan/apply pair stands.
    let mut h = vec![Span::bold(format!("turn {}", v.turn.n), Role::Text)];
    if let Some(n) = v.plan_ops {
        h.push(Span::new(" · plan ", Role::TextDim));
        h.push(Span::new(format!("✓ {n} ops"), Role::Accent));
        h.push(Span::new(" → apply ", Role::TextDim));
        match (&v.applied, v.apply_running) {
            (Some(rc), _) => h.push(Span::new(
                format!("✓ {}", rc.as_deref().unwrap_or("done")),
                Role::Accent,
            )),
            (None, true) => h.push(Span::new("◐ running", Role::Warn)),
            (None, false) => h.push(Span::new("waiting", Role::Warn)),
        }
    }
    h.push(Span::new(
        if v.working() {
            "  ◐ working"
        } else {
            "  idle"
        },
        if v.working() {
            Role::Warn
        } else {
            Role::TextMuted
        },
    ));
    out.push(h);
    out.push(vec![]);

    // The circuit: CLAUDE with one node per group.
    let total = v.groups.len() + v.idle.len();
    let mut i = 0;
    let hub_name = hub_label(v.agent.as_deref());
    let mut node = |g: &GroupStats, used: bool, out: &mut Vec<Line>| {
        let hub = if i == 0 {
            hub_name.clone()
        } else {
            " ".repeat(HUB_WIDTH)
        };
        let arm = if total == 1 {
            "──"
        } else if i == 0 {
            "┬─"
        } else if i + 1 == total {
            "└─"
        } else {
            "├─"
        };
        i += 1;
        let mut l = vec![
            Span::bold(hub, Role::Accent),
            Span::new(
                format!(" {arm} "),
                if used { Role::Accent } else { Role::LineStrong },
            ),
            Span::new(
                format!("{:<10}", g.group),
                if used { Role::Text } else { Role::TextMuted },
            ),
        ];
        if !used {
            l.push(Span::new(
                format!("idle · {}", ago(v.now_ms.saturating_sub(g.last_used_ms))),
                Role::TextMuted,
            ));
        } else {
            let (gl, role) = if g.running > 0 {
                ("◐", Role::Warn)
            } else if g.failed > 0 && g.ok == 0 {
                ("✗", Role::Danger)
            } else {
                ("✓", Role::Accent)
            };
            let mut t = format!("{gl} {}", g.last_tool);
            if g.calls > 1 {
                t.push_str(&format!(" ×{}", g.calls));
            }
            l.push(Span::new(t, role));
            if g.failed > 0 && g.ok > 0 {
                l.push(Span::new(format!(" · {} failed", g.failed), Role::Danger));
            }
        }
        out.push(l);
    };
    for g in &v.groups {
        node(g, true, &mut out);
    }
    for g in &v.idle {
        node(g, false, &mut out);
    }
    out.push(vec![]);

    // Flight recorder: the last calls of the turn.
    out.push(vec![Span::new("FLIGHT RECORDER", Role::TextDim)]);
    let skip = v.calls.len().saturating_sub(FLIGHT_LINES);
    for c in v.calls.iter().skip(skip) {
        let (gl, role) = glyph(&c.state);
        let at = c.start_ms.map_or(0, |t| t.saturating_sub(v.first_ms));
        let tool = format!(
            "{}.{}",
            c.group.as_deref().unwrap_or("?"),
            c.tool.as_deref().unwrap_or("?")
        );
        let dur = c.duration_ms.map_or("…".to_string(), |d| format!("{d}ms"));
        out.push(vec![
            Span::new(format!("+{:>4.1}s ", at as f64 / 1000.0), Role::TextMuted),
            Span::new(format!("{tool:<14}"), Role::Text),
            Span::new(format!("{gl} "), role),
            Span::new(format!("{dur:<7}"), Role::TextDim),
            Span::new(
                c.text.clone(),
                if role == Role::Danger {
                    Role::Danger
                } else {
                    Role::TextDim
                },
            ),
        ]);
    }
    out.push(vec![]);
    out.push(vec![
        Span::new("✓ done  ", Role::Accent),
        Span::new("◐ running  ", Role::Warn),
        Span::new("✗ failed  ", Role::Danger),
        Span::new(
            format!(
                "· {} calls · {:.1}s",
                v.calls.len(),
                v.last_ms.saturating_sub(v.first_ms) as f64 / 1000.0
            ),
            Role::TextMuted,
        ),
    ]);
    out
}

/// The Claude · Live lens (LIGHTCYCLE).
pub struct ClaudeLens {
    pub(crate) shared: Arc<Shared>,
}

impl Lens for ClaudeLens {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn register(
        &self,
        r: &mut flynnos_ui_core::Registrar<'_>,
    ) -> Result<(), flynnos_ui_core::RegistryError> {
        r.screen("live", "Claude · Live");
        Ok(())
    }

    fn panel_body(&self, panel: PanelId) -> Option<Body> {
        if panel != PanelId::CLAUDE {
            return None;
        }
        Some(
            self.shared
                .read(|s| match (&s.claude.value, &s.claude.error) {
                    (_, Some(e)) if s.claude.at.is_none() => Body::Empty(format!("no data · {e}")),
                    (Some(Some(v)), _) => {
                        let mut l = Vec::new();
                        if matches!(s.link, Link::Down { .. }) {
                            l.push(vec![Span::new("▲ link down · last activity", Role::Warn)]);
                        }
                        l.extend(lines(v));
                        Body::Text(l)
                    }
                    (Some(None), _) => Body::Empty(empty_text(s.claude_feed_started_ms)),
                    (None, _) => Body::Empty(match &s.link {
                        Link::NotConfigured => "no connector · see the System panel".into(),
                        Link::Down { .. } => "no data · ARCADE unreachable".into(),
                        _ => "reading the activity feed…".into(),
                    }),
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    fn view() -> ClaudeView {
        ClaudeView::parse(&fixtures::activity_fields(), "portal").unwrap()
    }

    fn text(v: &ClaudeView) -> Vec<String> {
        lines(v)
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn portal_is_hidden_and_the_turn_is_claudes() {
        let v = view();
        assert_eq!(v.turn.n, 41);
        // 5 of Claude's calls; PORTAL's 3 polls are not here
        assert_eq!(v.calls.len(), 5);
        assert!(
            v.calls
                .iter()
                .all(|c| c.group.as_deref() != Some("system") || c.tool.as_deref() != Some("get"))
        );
        assert_eq!(v.now_ms, 1_800_000_020_000);
        assert!(v.working(), "the apply is running");
        // only PORTAL in the window: nothing to show
        let mut f = fixtures::activity_fields();
        let only: Vec<Value> = f["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["agent"] == "portal")
            .cloned()
            .collect();
        f["events"] = Value::Array(only);
        assert!(ClaudeView::parse(&f, "portal").is_none());
    }

    #[test]
    fn an_empty_feed_says_when_it_restarted() {
        // 2026-12-06 22:12 UTC is 15:12 in Phoenix (no DST, UTC-7)
        let ms: u64 = 1_796_595_120_000;
        assert_eq!(feed_started_ms(ms * 1024 + 5), Some(ms));
        assert_eq!(feed_started_ms(1), None);
        assert_eq!(home_hhmm(ms).as_deref().map(str::len), Some(5), "HH:MM");
        let t = empty_text(Some(ms));
        assert!(
            t.starts_with("feed restarted at ") && t.contains("waiting"),
            "{t}"
        );
        assert!(empty_text(None).starts_with("no Claude session yet"));
    }

    #[test]
    fn the_hub_is_named_after_the_agent() {
        assert_eq!(view().agent.as_deref(), Some("claude"));
        assert_eq!(hub_label(Some("codex")), "CODEX ");
        assert_eq!(hub_label(Some("gemini-cli")), "GEMIN…");
        assert_eq!(hub_label(None), "CLAUDE");
        let mut f = fixtures::activity_fields();
        for e in f["events"].as_array_mut().unwrap() {
            if e["agent"] == "claude" {
                e["agent"] = "codex".into();
            }
        }
        let t = text(&ClaudeView::parse(&f, "portal").unwrap()).join("\n");
        assert!(t.contains("CODEX  ┬─ items"), "{t}");
    }

    #[test]
    fn server_text_is_cleaned() {
        let mut f = fixtures::activity_fields();
        for e in f["events"].as_array_mut().unwrap() {
            if e["agent"] == "claude" {
                e["agent"] = "cl\u{1b}[2Jau\u{202e}de".into();
            }
        }
        let v = ClaudeView::parse(&f, "portal").unwrap();
        assert_eq!(v.agent.as_deref(), Some("cl[2Jaude"));
        let t = text(&v).join("\n");
        assert!(!t.contains('\u{1b}') && !t.contains('\u{202e}'), "{t:?}");
    }

    #[test]
    fn panel_text() {
        let t = text(&view()).join("\n");
        for want in [
            "turn 41 · plan ✓ 3 ops → apply ◐ running  ◐ working",
            "CLAUDE ┬─ items     ◐ apply ×4",
            "├─ system    ✗ brief",
            "└─ claims    idle · 19s ago",
            "FLIGHT RECORDER",
            "+ 0.0s items.find",
            "✗ ",
            "5 calls · 8.0s",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
    }

    #[test]
    fn finished_apply_shows_the_receipt() {
        let mut f = fixtures::activity_fields();
        let evs = f["events"].as_array_mut().unwrap();
        evs.retain(|e| e["call"] != "c-1.5" || e["k"] == "start");
        evs.push(serde_json::json!({"seq": 99, "t": 1_800_000_021_000u64, "turn": "t-1.41", "call": "c-1.5",
            "k": "apply", "plan_id": "pl-9", "applied": 3, "items": 3, "receipt": "rc-12", "replayed": false}));
        evs.push(serde_json::json!({"seq": 100, "t": 1_800_000_021_100u64, "turn": "t-1.41", "call": "c-1.5",
            "k": "done", "ok": true, "ms": 90, "summary": "rc-12, 3 ops, 3 items", "bytes": 100}));
        let v = ClaudeView::parse(&f, "portal").unwrap();
        let t = text(&v).join("\n");
        assert!(t.contains("apply ✓ rc-12  idle"), "{t}");
        assert!(!v.working());
    }
}
