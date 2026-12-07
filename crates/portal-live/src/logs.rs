//! The Logs panel (I/O TOWER): `find {view:"logs"}` for the newest lines and
//! `get @logs` for which sources exist, shown as lanes (tabs) per top-level
//! source with a count of the warnings and errors in the window.
//!
//! The server already applies its own level floor (info); the panel adds a
//! second, local one (`e` cycles info, warn, error) over the fetched window.
//! Newest first, so the latest line is always on screen.

use crate::client::{LinkError, McpClient};
use crate::state::{Link, Shared};
use crate::text::clean;
use flynnos_ui_core::actions::Scope;
use flynnos_ui_core::view::Line;
use flynnos_ui_core::{Action, ActionId, Body, Lens, LensOutcome, PanelId, Role, Span};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// How often `@logs` (the lane list) is read.
const REGISTRY_EVERY: Duration = Duration::from_secs(10);
/// Lines asked for per poll.
const WINDOW: usize = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn parse(s: &str) -> Level {
        match s {
            "error" => Level::Error,
            "warn" => Level::Warn,
            "info" => Level::Info,
            "debug" => Level::Debug,
            _ => Level::Trace,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }

    fn role(self) -> Role {
        match self {
            Level::Error => Role::Danger,
            Level::Warn => Role::Warn,
            Level::Info => Role::Accent,
            _ => Role::TextDim,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub seq: u64,
    /// `HH:MM:SS` in the ledger's home zone: when the line last happened
    /// (a folded line keeps its first `t`, so this is `last_t` for one).
    pub time: String,
    /// The same instant, in ms since 1970: what the lines are ordered by.
    pub at_ms: u64,
    pub source: String,
    pub level: Level,
    pub message: String,
    /// Identical lines folded into this one (`x N`).
    pub count: u64,
    /// A rate-limit marker: this many lines were dropped.
    pub dropped: Option<u64>,
}

impl Entry {
    fn lane(&self) -> &str {
        self.source.split('.').next().unwrap_or(&self.source)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogsView {
    /// Oldest first, so the newest is the last (the bottom of the panel).
    pub entries: Vec<Entry>,
    /// Top-level source names known to the feed, sorted.
    pub lanes: Vec<String>,
    /// When `lanes` last came from `@logs` (it is read less often than the tail).
    pub lanes_at: Option<std::time::Instant>,
}

impl LogsView {
    /// From the `find` reply and, when it was read this time, the `@logs`
    /// fields; `known` are the lanes of the previous reading.
    pub fn parse(find: &Value, registry: Option<&Value>, known: &[String]) -> LogsView {
        let mut entries: Vec<Entry> = find["results"][0]["entries"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let t = e["t_local"].as_str().unwrap_or("");
                        let first = e["t"].as_u64().unwrap_or(0);
                        // a repeated line is folded into its first entry: its
                        // `t` stays old while `last_t` moves on
                        let at_ms = e["last_t"].as_u64().unwrap_or(first).max(first);
                        Some(Entry {
                            seq: e["seq"].as_u64()?,
                            time: if at_ms == first {
                                clean(t.get(11..19).unwrap_or("--:--:--"))
                            } else {
                                local_hms(at_ms, t)
                            },
                            at_ms,
                            source: clean(e["source"].as_str()?),
                            level: Level::parse(e["level"].as_str().unwrap_or("")),
                            message: clean(e["message"].as_str().unwrap_or("")),
                            count: e["count"].as_u64().unwrap_or(1),
                            dropped: e["dropped"].as_u64(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        entries.sort_by_key(|e| (e.at_ms, e.seq));
        let mut lanes: Vec<String> = match registry {
            Some(r) => r["sources"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s["source"].as_str())
                        .map(|s| clean(s.split('.').next().unwrap_or(s)))
                        .collect()
                })
                .unwrap_or_default(),
            None => known.to_vec(),
        };
        lanes.extend(entries.iter().map(|e| e.lane().to_string()));
        lanes.sort();
        lanes.dedup();
        LogsView {
            entries,
            lanes,
            lanes_at: registry.map(|_| std::time::Instant::now()),
        }
    }
}

/// `HH:MM:SS` of the instant `at_ms` in the zone of `t_local`
/// (`2026-12-06T16:13:09.362-07:00`), which carries the offset.
fn local_hms(at_ms: u64, t_local: &str) -> String {
    let off = t_local
        .len()
        .checked_sub(6)
        .and_then(|i| t_local.get(i..))
        .and_then(|z| {
            let sign = match z.as_bytes().first()? {
                b'+' => 1i64,
                b'-' => -1i64,
                _ => return None,
            };
            let h: i64 = z.get(1..3)?.parse().ok()?;
            let m: i64 = z.get(4..6)?.parse().ok()?;
            Some(sign * (h * 3600 + m * 60))
        })
        .unwrap_or(0);
    let secs = i64::try_from(at_ms / 1000).unwrap_or(0) + off;
    let d = secs.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", d / 3600, d % 3600 / 60, d % 60)
}

/// The poll job.
pub fn poll(client: &mut McpClient, shared: &Shared) -> Result<String, LinkError> {
    let t = Duration::from_secs(10);
    let r = (|| {
        let find = client.call(
            "find",
            json!({"queries": [{"view": "logs", "limit": WINDOW}], "max_bytes": 120_000}),
            t,
        )?;
        // The lane list changes rarely: the registry is read every 10 s, the
        // tail every poll.
        let (known, at) = shared.read(|s| match &s.logs.value {
            Some(v) => (v.lanes.clone(), v.lanes_at),
            None => (Vec::new(), None),
        });
        let reg = if at.is_some_and(|t| t.elapsed() < REGISTRY_EVERY) {
            None
        } else {
            Some(client.call("get", json!({"ids": ["@logs"]}), t)?)
        };
        let mut v = LogsView::parse(
            &find,
            reg.as_ref().map(|r| &r["items"][0]["fields"]),
            &known,
        );
        if reg.is_none() {
            v.lanes_at = at; // the lanes are the old ones, and as old as they were
        }
        Ok::<_, LinkError>(v)
    })();
    match r {
        Ok(v) => {
            let d = format!("{} lines · {} sources", v.entries.len(), v.lanes.len());
            shared.update(|s| s.logs.set(v));
            Ok(d)
        }
        Err(e @ LinkError::Tool(..)) => {
            shared.update(|s| s.logs.fail(e.to_string()));
            Err(e)
        }
        Err(e) => Err(e),
    }
}

const FLOORS: [Level; 3] = [Level::Info, Level::Warn, Level::Error];

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        format!("{s:<n$}")
    } else {
        let mut t: String = s.chars().take(n - 1).collect();
        t.push('…');
        t
    }
}

/// The lane tabs and a blank line (they stay on top), and the log lines for
/// lane `tab` (0 = ALL), oldest first: the newest is the last.
pub fn parts(v: &LogsView, tab: usize, floor: Level) -> (Vec<Line>, Vec<Line>) {
    let mut all = lines(v, tab, floor);
    let body = all.split_off(2.min(all.len()));
    // the tab line and the blank line under it are `lines()`' first two
    debug_assert!(all.len() == 2, "lines() starts with the tabs and a blank");
    (all, body)
}

/// The lane tabs line and the log lines for lane `tab` (0 = ALL).
pub fn lines(v: &LogsView, tab: usize, floor: Level) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    // a rate-limit marker always shows: it says lines are missing
    let in_floor = |e: &&Entry| e.level >= floor || e.dropped.is_some();
    let mut tabs: Vec<Span> = Vec::new();
    let names: Vec<&str> = std::iter::once("all")
        .chain(v.lanes.iter().map(String::as_str))
        .collect();
    let tab = tab.min(names.len() - 1);
    for (i, n) in names.iter().enumerate() {
        let hot = v
            .entries
            .iter()
            .filter(|e| (i == 0 || e.lane() == *n) && e.level >= Level::Warn)
            .map(|e| e.level)
            .max();
        let quiet = i > 0 && !v.entries.iter().any(|e| e.lane() == *n);
        let role = if i == tab {
            Role::Accent
        } else if quiet {
            Role::TextMuted
        } else {
            Role::TextDim
        };
        let mut label = n.to_uppercase();
        if i == tab {
            label = format!("[{label}]");
        }
        tabs.push(if i == tab {
            Span::bold(label, role)
        } else {
            Span::new(label, role)
        });
        if i > 0 {
            let c = v
                .entries
                .iter()
                .filter(|e| e.lane() == *n && e.level >= Level::Warn)
                .count();
            if c > 0 {
                tabs.push(Span::new(
                    format!(" {c}"),
                    if hot == Some(Level::Error) {
                        Role::Danger
                    } else {
                        Role::Warn
                    },
                ));
            }
        }
        tabs.push(Span::new("  ", Role::Text));
    }
    tabs.push(Span::new(
        format!("≥ {} · [ ] lanes · e level", floor.label().to_lowercase()),
        Role::TextMuted,
    ));
    out.push(tabs);
    out.push(vec![]);

    let lane = names[tab];
    let shown: Vec<&Entry> = v
        .entries
        .iter()
        .filter(|e| tab == 0 || e.lane() == lane)
        .filter(in_floor)
        .collect();
    if shown.is_empty() {
        out.push(vec![Span::new(
            format!("nothing at ≥ {} in {}", floor.label().to_lowercase(), lane),
            Role::TextMuted,
        )]);
    }
    for e in shown {
        let mut l = vec![Span::new(format!("{} ", e.time), Role::TextDim)];
        if e.dropped.is_some() {
            l.push(Span::new("····  ", Role::TextMuted));
        } else {
            l.push(Span::bold(
                format!("{:<6}", e.level.label()),
                e.level.role(),
            ));
        }
        l.push(Span::new(
            format!("{} ", clip(&e.source, 14)),
            Role::TextDim,
        ));
        l.push(Span::new(
            e.message.clone(),
            if e.dropped.is_some() {
                Role::TextMuted
            } else {
                Role::Text
            },
        ));
        if e.count > 1 {
            l.push(Span::new(format!(" ×{}", e.count), Role::Warn));
        }
        out.push(l);
    }
    out
}

/// The Logs lens (I/O TOWER): `[` and `]` change lane, `e` the level floor.
pub struct LogsLens {
    pub(crate) shared: Arc<Shared>,
    tab: usize,
    floor: usize,
}

impl LogsLens {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        LogsLens {
            shared,
            tab: 0,
            floor: 0,
        }
    }

    fn lane_count(&self) -> usize {
        self.shared
            .read(|s| s.logs.value.as_ref().map_or(0, |v| v.lanes.len()))
            + 1
    }
}

impl Lens for LogsLens {
    fn id(&self) -> &'static str {
        "logs"
    }

    fn register(
        &self,
        r: &mut flynnos_ui_core::Registrar<'_>,
    ) -> Result<(), flynnos_ui_core::RegistryError> {
        r.screen("feed", "Logs");
        let panel = Scope::panel("logs");
        r.action(
            Action::new("logs.lane.next", "Logs: next lane")
                .key("]")
                .scope(panel.clone())
                .footer("lane"),
        )?;
        r.action(
            Action::new("logs.lane.prev", "Logs: previous lane")
                .key("[")
                .scope(panel.clone()),
        )?;
        r.action(
            Action::new("logs.level", "Logs: cycle the level floor")
                .key("e")
                .scope(panel)
                .footer("level"),
        )
    }

    fn run(&mut self, action: &ActionId) -> LensOutcome {
        let n = self.lane_count();
        match action.as_str() {
            "logs.lane.next" => self.tab = (self.tab + 1) % n,
            "logs.lane.prev" => self.tab = (self.tab + n - 1) % n,
            "logs.level" => self.floor = (self.floor + 1) % FLOORS.len(),
            _ => {}
        }
        LensOutcome::None
    }

    fn panel_body(&self, panel: PanelId) -> Option<Body> {
        if panel != PanelId::LOGS {
            return None;
        }
        Some(self.shared.read(|s| match &s.logs.value {
            None => Body::Empty(match (&s.logs.error, &s.link) {
                (Some(e), _) => format!("no data · {e}"),
                (_, Link::NotConfigured) => "no connector · see the System panel".into(),
                (_, Link::Down { .. }) => "no data · ARCADE unreachable".into(),
                _ => "reading the log feed…".into(),
            }),
            Some(v) => {
                let (mut head, body) = parts(v, self.tab, FLOORS[self.floor]);
                if matches!(s.link, Link::Down { .. }) {
                    head.insert(
                        0,
                        vec![Span::new(
                            "▲ link down · showing the last lines",
                            Role::Warn,
                        )],
                    );
                }
                Body::Tail { head, lines: body }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    fn view() -> LogsView {
        LogsView::parse(
            &fixtures::logs_find_reply(),
            Some(&fixtures::logs_registry_fields()),
            &[],
        )
    }

    fn text(l: &[Line]) -> Vec<String> {
        l.iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn parses_oldest_first_with_the_newest_last_and_a_folded_line_at_its_last_time() {
        let v = view();
        assert_eq!(v.entries[0].seq, 1);
        // the folded line (first seen 14:20:12) last happened at 14:22:12, so
        // it is the newest, and shows that time
        let last = v.entries.last().unwrap();
        assert_eq!(
            (last.seq, last.time.as_str(), last.count),
            (4, "14:22:12", 3)
        );
        assert_eq!(v.entries[v.entries.len() - 2].time, "14:22:07");
        assert_eq!(
            v.lanes,
            ["arcade", "backup", "mcp", "plugin", "radio", "usb"]
        );
        assert_eq!(v.entries[0].dropped, Some(120));
    }

    #[test]
    fn lanes_are_kept_when_the_registry_is_not_read() {
        let first = view();
        assert!(first.lanes_at.is_some());
        let again = LogsView::parse(&fixtures::logs_find_reply(), None, &first.lanes);
        assert_eq!(again.lanes, first.lanes);
        assert_eq!(again.lanes_at, None, "the registry was not read this time");
    }

    #[test]
    fn server_text_is_cleaned() {
        let mut f = fixtures::logs_find_reply();
        f["results"][0]["entries"][5]["message"] = json!("hi\u{1b}[31m \u{202e}there");
        let v = LogsView::parse(&f, None, &[]);
        assert!(v.entries.iter().any(|e| e.message == "hi[31m there"));
    }

    #[test]
    fn all_lane_at_info() {
        let t = text(&lines(&view(), 0, Level::Info));
        assert!(
            t[0].starts_with("[ALL]  ARCADE 1  BACKUP  MCP 1  PLUGIN 1  RADIO  USB"),
            "{}",
            t[0]
        );
        assert!(t[0].contains("≥ info"));
        assert!(t[2].starts_with("14:12:00 ····"), "{}", t[2]);
        assert!(t.last().unwrap().starts_with("14:22:12 WARN"), "{t:?}");
        let all = t.join("\n");
        assert!(all.contains("ERROR mcp"), "{all}");
        assert!(all.contains("×3"), "{all}");
        assert!(all.contains("····"), "{all}");
        // oldest first: the newest is at the bottom
        let pos = |s: &str| all.find(s).unwrap();
        assert!(pos("14:15:44") < pos("14:21:58") && pos("14:21:58") < pos("14:22:07"));
        assert!(pos("14:22:07") < pos("14:22:12"));
    }

    #[test]
    fn lane_and_floor_filter() {
        let t = text(&lines(&view(), 3, Level::Info)); // MCP
        assert_eq!(t.len(), 3, "{t:?}");
        assert!(t[2].contains("conflict"));
        let t = text(&lines(&view(), 0, Level::Error));
        assert_eq!(t.len(), 4, "the error and the drop marker: {t:?}");
        let t = text(&lines(&view(), 5, Level::Warn)); // RADIO: no lines at all
        assert!(t[2].contains("nothing at ≥ warn in radio"), "{t:?}");
    }
}
