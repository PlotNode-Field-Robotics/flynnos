//! The System · ARCADE panel (RECOGNIZER): `get {ids:["@system"], view:"full"}`
//! parsed into a [`SystemView`] and drawn as lines of themed spans.
//!
//! The panel shows only what RECOGNIZER collected: the gauges, the busiest
//! processes, pending OS updates, the device count, the newest Sea backup and
//! whether the Knowledge Store exists. A reading the box cannot give (a null)
//! is drawn as `…`, never as a made-up value. Fields it does not collect yet
//! (`not_collected`) are named in one quiet line.

use crate::client::{LinkError, McpClient};
use crate::state::{Link, Shared};
use crate::text::clean;
use flynnos_ui_core::view::Line;
use flynnos_ui_core::{Action, ActionId, Body, Lens, LensOutcome, PanelId, Role, Scope, Span};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// Width of a bar in cells.
const BAR: usize = 14;
/// Sparkline samples shown.
const SPARK: usize = 14;
const SPARK_GLYPHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

#[derive(Clone, Debug, PartialEq)]
pub struct SystemView {
    pub cpu_pct: Option<f64>,
    pub load: Option<[f64; 3]>,
    pub mem_pct: Option<f64>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub disk_pct: Option<f64>,
    pub temp_c: Option<f64>,
    /// Raspberry Pi power flags: (ok now, under-voltage since boot, throttled since boot).
    pub power: Option<(bool, bool, bool)>,
    pub uptime_s: Option<u64>,
    pub os: Option<String>,
    pub net: Vec<(String, bool)>,
    pub failed_units: Option<u64>,
    pub clock_synced: Option<bool>,
    pub cpu_hist: Vec<f64>,
    pub not_collected: Vec<String>,
    /// The server's clock at the reading (ms since the epoch): ages are
    /// measured against it, never against this Mac's clock.
    pub at_ms: Option<u64>,
    /// Packages the OS could upgrade.
    pub updates: Option<u64>,
    pub top_cpu: Vec<Proc>,
    pub top_mem: Vec<Proc>,
    pub backup: Option<BackupView>,
    /// Devices configured on the box (`None`: not allowed to read them).
    pub devices: Option<u64>,
    /// Whether the Knowledge Store exists yet.
    pub knowledge_built: Option<bool>,
    /// The Up list (`@system`'s `up`), worst first; `None`: not readable.
    pub up: Option<Vec<UpTarget>>,
}

/// One line of the Up list (docs/design/plugins.md).
#[derive(Clone, Debug, PartialEq)]
pub struct UpTarget {
    pub id: String,
    pub name: String,
    /// `up`, `down`, `key_failed`, `stale`, `updating`, `unknown`, `off`.
    pub state: String,
    pub word: String,
    pub why: Option<String>,
    pub failed_level: Option<String>,
    pub latency_ms: Option<u64>,
    pub version: Option<String>,
    pub important: bool,
    pub checked_s_ago: Option<u64>,
    pub seen_s_ago: Option<u64>,
    pub changed_s_ago: Option<u64>,
}

fn up_targets(v: &Value) -> Option<Vec<UpTarget>> {
    let list = v["targets"].as_array()?;
    let text = |t: &Value, k: &str| t[k].as_str().map(clean);
    Some(
        list.iter()
            .filter_map(|t| {
                Some(UpTarget {
                    id: text(t, "id")?,
                    name: text(t, "name")?,
                    state: text(t, "state")?,
                    word: text(t, "word")?,
                    why: text(t, "why"),
                    failed_level: text(t, "failed_level"),
                    latency_ms: t["latency_ms"].as_u64(),
                    version: text(t, "version"),
                    important: t["important"].as_bool().unwrap_or(false),
                    checked_s_ago: t["checked_s_ago"].as_u64(),
                    seen_s_ago: t["seen_s_ago"].as_u64(),
                    changed_s_ago: t["changed_s_ago"].as_u64(),
                })
            })
            .take(UP_LETTERS.len() * 2)
            .collect(),
    )
}

/// The keys that open a target's details, in list order (the plain letters
/// are all taken by other panels and the global keys).
pub const UP_LETTERS: [char; 8] = ['B', 'E', 'I', 'N', 'Q', 'T', 'U', 'Y'];

/// One busy process.
#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub name: String,
    pub cpu_pct: f64,
    pub rss_bytes: u64,
}

/// The newest Sea backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupView {
    /// `YYYY-MM-DD` from the file name; `None`: the folder holds no backup.
    pub date: Option<String>,
    pub modified_ms: Option<u64>,
}

fn procs(v: &Value) -> Vec<Proc> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some(Proc {
                        name: clean(p["name"].as_str()?),
                        cpu_pct: p["cpu_pct"].as_f64().unwrap_or(0.0),
                        rss_bytes: p["rss_bytes"].as_u64().unwrap_or(0),
                    })
                })
                .take(5)
                .collect()
        })
        .unwrap_or_default()
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64()
}

impl SystemView {
    /// From the `fields` of the `@system` item.
    pub fn parse(fields: &Value) -> SystemView {
        let load = fields["cpu"]["load"]
            .as_array()
            .and_then(|a| Some([f(a.first()?)?, f(a.get(1)?)?, f(a.get(2)?)?]));
        let power = fields["power"].as_object().map(|p| {
            let sb = &p["since_boot"];
            (
                p.get("ok").and_then(Value::as_bool).unwrap_or(true),
                sb["under_voltage"].as_bool().unwrap_or(false),
                sb["throttled"].as_bool().unwrap_or(false),
            )
        });
        let os = fields["os"].as_object().map(|o| {
            let name = clean(o.get("name").and_then(Value::as_str).unwrap_or("linux"));
            match o.get("arch").and_then(Value::as_str) {
                Some(a) => format!("{name} · {}", clean(a)),
                None => name.to_string(),
            }
        });
        SystemView {
            cpu_pct: f(&fields["cpu"]["pct"]),
            load,
            mem_pct: f(&fields["memory"]["pct"]),
            mem_used: fields["memory"]["used_bytes"].as_u64(),
            mem_total: fields["memory"]["total_bytes"].as_u64(),
            disk_pct: f(&fields["disk"]["pct"]),
            temp_c: f(&fields["temp"]["soc_c"]),
            power,
            uptime_s: fields["uptime_s"].as_u64(),
            os,
            net: fields["net"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|i| Some((clean(i["name"].as_str()?), i["up"].as_bool()?)))
                        .collect()
                })
                .unwrap_or_default(),
            failed_units: fields["failed_units"]["count"].as_u64(),
            clock_synced: fields["clock"]["synced"].as_bool(),
            cpu_hist: fields["history"]["cpu_pct"]
                .as_array()
                .map(|a| a.iter().filter_map(f).collect())
                .unwrap_or_default(),
            not_collected: fields["not_collected"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(|s| clean(&s.replace('_', " "))))
                        .collect()
                })
                .unwrap_or_default(),
            at_ms: fields["at_ms"].as_u64(),
            updates: fields["updates"]["pending"].as_u64(),
            top_cpu: procs(&fields["top_processes"]["by_cpu"]),
            top_mem: procs(&fields["top_processes"]["by_mem"]),
            backup: fields["backup"].as_object().map(|b| BackupView {
                date: b
                    .get("date")
                    .and_then(Value::as_str)
                    .map(clean)
                    .filter(|d| d.len() == 10),
                modified_ms: b.get("modified_ms").and_then(Value::as_u64),
            }),
            devices: fields["devices"]["configured"].as_u64(),
            knowledge_built: fields["knowledge"]["built"].as_bool(),
            up: up_targets(&fields["up"]),
        }
    }
}

/// The poll job: one `get`, parsed into the shared state. Returns the
/// load-screen detail line.
pub fn poll(client: &mut McpClient, shared: &Shared) -> Result<String, LinkError> {
    let r = client.call(
        "get",
        json!({"ids": ["@system"], "view": "full"}),
        Duration::from_secs(10),
    );
    match r {
        Ok(body) => {
            let item = body["items"]
                .as_array()
                .and_then(|a| a.first())
                .ok_or_else(|| LinkError::Protocol("no @system item".into()))?;
            let v = SystemView::parse(&item["fields"]);
            let detail = format!(
                "{}{}",
                v.os.clone().unwrap_or_else(|| "linux".into()),
                v.uptime_s
                    .map(|s| format!(" · up {}", uptime(s)))
                    .unwrap_or_default()
            );
            shared.update(|s| s.system.set(v));
            Ok(detail)
        }
        Err(e @ LinkError::Tool(..)) => {
            shared.update(|s| s.system.fail(e.to_string()));
            Err(e)
        }
        Err(e) => Err(e),
    }
}

pub fn uptime(s: u64) -> String {
    let (d, h, m) = (s / 86_400, s % 86_400 / 3_600, s % 3_600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

fn gib(b: u64) -> String {
    let g = b as f64 / (1u64 << 30) as f64;
    if g >= 10.0 {
        format!("{g:.0}")
    } else {
        format!("{g:.1}")
    }
}

fn level(pct: f64) -> Role {
    if pct >= 90.0 {
        Role::Danger
    } else if pct >= 75.0 {
        Role::Warn
    } else {
        Role::Accent
    }
}

fn bar(pct: f64, role: Role) -> Vec<Span> {
    let filled = ((pct.clamp(0.0, 100.0) / 100.0) * BAR as f64).round() as usize;
    vec![
        Span::new("━".repeat(filled), role),
        Span::new("─".repeat(BAR - filled), Role::LineStrong),
    ]
}

fn spark(hist: &[f64]) -> Vec<Span> {
    let tail = &hist[hist.len().saturating_sub(SPARK)..];
    let s: String = tail
        .iter()
        .map(|v| SPARK_GLYPHS[((v.clamp(0.0, 100.0) / 100.0) * 7.0).round() as usize])
        .collect();
    let pad = " ".repeat(BAR.saturating_sub(tail.len()));
    vec![Span::new(pad, Role::Text), Span::new(s, Role::Accent)]
}

fn row(label: &str, mut rest: Vec<Span>) -> Line {
    let mut l = vec![Span::new(format!("{label:<8}"), Role::TextDim)];
    l.append(&mut rest);
    l
}

fn kv(label: &str, value: &str, role: Role) -> Line {
    row(label, vec![Span::new(value.to_string(), role)])
}

/// The panel's lines for a snapshot.
pub fn lines(v: &SystemView) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let dash = || Span::new("  …", Role::TextMuted);

    // CPU: a sparkline of recent samples, then the number.
    let mut cpu = if v.cpu_hist.len() > 1 {
        spark(&v.cpu_hist)
    } else {
        vec![Span::new(" ".repeat(BAR), Role::Text)]
    };
    cpu.push(match v.cpu_pct {
        Some(p) => Span::new(format!("  {p:>3.0}%"), Role::Text),
        None => dash(),
    });
    out.push(row("CPU", cpu));

    let mut mem = match v.mem_pct {
        Some(p) => bar(p, level(p)),
        None => vec![Span::new(" ".repeat(BAR), Role::Text)],
    };
    if let (Some(u), Some(t)) = (v.mem_used, v.mem_total) {
        mem.push(Span::new(format!("  {}/{}G", gib(u), gib(t)), Role::Text));
    }
    out.push(row("RAM", mem));

    if let Some(p) = v.disk_pct {
        let mut d = bar(p, level(p));
        d.push(Span::new(format!("  {p:>3.0}%"), Role::Text));
        out.push(row("DISK", d));
    }
    if let Some(t) = v.temp_c {
        let role = if t >= 80.0 {
            Role::Danger
        } else if t >= 65.0 {
            Role::Warn
        } else {
            Role::Accent
        };
        let mut b = bar(t / 85.0 * 100.0, role);
        b.push(Span::new(format!("  {t:.0}°C"), role));
        out.push(row("TEMP", b));
    }
    out.push(vec![]);

    if let Some((ok, under, throttled)) = v.power {
        let mut p = Vec::new();
        if ok && !under && !throttled {
            p.push(Span::new("✓ ok", Role::Accent));
        } else if !ok {
            p.push(Span::new("▲ undervolt or throttled now", Role::Danger));
        } else {
            let what = if under { "undervolt" } else { "throttled" };
            p.push(Span::new("✓ ok · ", Role::Accent));
            p.push(Span::new(format!("▲ {what} since boot"), Role::Warn));
        }
        out.push(row("power", p));
    }
    if let Some(n) = v.failed_units {
        out.push(kv(
            "failed",
            &format!("{n} unit{}", if n == 1 { "" } else { "s" }),
            if n == 0 { Role::Accent } else { Role::Danger },
        ));
    }
    if let Some(s) = v.clock_synced {
        out.push(kv(
            "clock",
            if s { "synced" } else { "not synced" },
            if s { Role::Accent } else { Role::Warn },
        ));
    }
    if !v.net.is_empty() {
        let text = v
            .net
            .iter()
            .map(|(n, up)| format!("{n} {}", if *up { "up" } else { "down" }))
            .collect::<Vec<_>>()
            .join(" · ");
        out.push(kv("net", &text, Role::Text));
    }
    if let Some(s) = v.uptime_s {
        out.push(kv("uptime", &uptime(s), Role::Text));
    }
    if let Some(os) = &v.os {
        out.push(kv("os", os, Role::Text));
    }
    if let Some([a, b, c]) = v.load {
        out.push(kv("load", &format!("{a:.2} {b:.2} {c:.2}"), Role::Text));
    }
    out.extend(up_lines(v));
    out.extend(inventory(v));
    if !v.not_collected.is_empty() {
        out.push(vec![]);
        // Short lines: the panel is narrow and a clipped line hides names.
        let mut cur = String::from("not collected yet:");
        for n in &v.not_collected {
            if cur.len() + n.len() + 2 > 30 {
                out.push(vec![Span::new(std::mem::take(&mut cur), Role::TextMuted)]);
                cur = String::from(" ");
            }
            cur.push_str(&format!(" {n},"));
        }
        out.push(vec![Span::new(
            cur.trim_end_matches(',').to_string(),
            Role::TextMuted,
        )]);
    }
    out
}

fn state_role(state: &str) -> Role {
    match state {
        "up" => Role::Accent,
        "down" | "key_failed" => Role::Danger,
        "stale" | "updating" => Role::Warn,
        _ => Role::TextMuted,
    }
}

/// `just now`, `40s ago`, `4m ago`.
fn when(s: u64) -> String {
    if s < 10 {
        "just now".to_string()
    } else {
        format!("{} ago", age(s * 1000))
    }
}

/// The Up section: one line per target, worst first (F-046.3). A letter in
/// front opens the target's details.
fn up_lines(v: &SystemView) -> Vec<Line> {
    let Some(list) = v.up.as_ref().filter(|l| !l.is_empty()) else {
        return Vec::new();
    };
    let mut out: Vec<Line> = vec![vec![], vec![Span::new("Up", Role::TextDim)]];
    for (i, t) in list.iter().enumerate() {
        let role = state_role(&t.state);
        let key = UP_LETTERS.get(i).map_or(' ', |c| *c);
        let dot = match t.state.as_str() {
            "off" => "○",
            "unknown" => "…",
            _ => "●",
        };
        let mut rest = vec![format!("{} · {}", t.name, t.word)];
        match t.state.as_str() {
            "up" => {
                if let Some(ms) = t.latency_ms {
                    rest.push(format!("{ms} ms"));
                }
                if let Some(s) = t.checked_s_ago {
                    rest.push(when(s));
                }
            }
            "off" | "unknown" => {}
            _ => {
                if let Some(w) = &t.why {
                    rest.push(w.clone());
                }
                if let Some(s) = t.seen_s_ago {
                    rest.push(format!("seen {}", when(s)));
                }
            }
        }
        out.push(vec![
            Span::new(format!("{key} "), Role::TextDim),
            Span::new(format!("{dot} "), role),
            Span::new(
                rest.join(" · "),
                if role == Role::TextMuted {
                    role
                } else {
                    Role::Text
                },
            ),
        ]);
    }
    out
}

/// The details of one target, for its pop-up.
fn up_details(t: &UpTarget) -> Vec<Line> {
    let role = state_role(&t.state);
    let mut out: Vec<Line> = vec![
        vec![
            Span::new(format!("{} ", t.name), Role::Text),
            Span::new(format!("● {}", t.word), role),
        ],
        vec![],
    ];
    if let Some(w) = &t.why {
        out.push(kv("why", w, role));
    }
    if let Some(l) = &t.failed_level {
        out.push(kv("failed", &l.replace('_', " "), Role::Text));
    }
    if let Some(ms) = t.latency_ms {
        out.push(kv("latency", &format!("{ms} ms"), Role::Text));
    }
    out.push(kv(
        "version",
        t.version.as_deref().unwrap_or("not reported"),
        Role::Text,
    ));
    for (label, v) in [
        ("checked", t.checked_s_ago),
        ("seen", t.seen_s_ago),
        ("changed", t.changed_s_ago),
    ] {
        out.push(kv(label, &v.map_or("never".to_string(), when), Role::Text));
    }
    out.push(kv(
        "kind",
        if t.important { "important" } else { "ordinary" },
        Role::Text,
    ));
    out.push(vec![]);
    out.push(vec![Span::new(
        "GEM: registry/health · get @health/".to_string() + &t.id,
        Role::TextMuted,
    )]);
    out.push(vec![Span::new("q closes", Role::TextMuted)]);
    out
}

/// `37s`, `14m`, `5h`, `3d`: an age, one unit.
pub fn age(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..=89 => format!("{s}s"),
        90..=5_399 => format!("{}m", (s + 30) / 60),
        5_400..=129_599 => format!("{}h", (s + 1_800) / 3_600),
        _ => format!("{}d", (s + 43_200) / 86_400),
    }
}

/// `180M`, `1.2G`, `900K`.
fn size(b: u64) -> String {
    const M: u64 = 1 << 20;
    if b >= 1 << 30 {
        format!("{:.1}G", b as f64 / (1u64 << 30) as f64)
    } else if b >= 10 * M {
        format!("{}M", b / M)
    } else if b >= M {
        format!("{:.1}M", b as f64 / M as f64)
    } else {
        format!("{}K", b / 1024)
    }
}

/// A process row for a narrow panel: name, CPU, memory.
fn proc_row(p: &Proc, with_cpu: bool) -> Line {
    let name: String = p.name.chars().take(13).collect();
    let mut l = vec![Span::new(format!("  {name:<13}"), Role::Text)];
    if with_cpu {
        let role = if p.cpu_pct >= 80.0 {
            Role::Warn
        } else {
            Role::Text
        };
        l.push(Span::new(format!(" {:>4.0}%", p.cpu_pct), role));
    }
    l.push(Span::new(
        format!(" {:>5}", size(p.rss_bytes)),
        Role::TextDim,
    ));
    l
}

/// Updates, devices, backup, knowledge and the busiest processes.
fn inventory(v: &SystemView) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let unknown = || Span::new("…", Role::TextMuted);
    out.push(vec![]);
    out.push(row(
        "updates",
        vec![match v.updates {
            Some(0) => Span::new("up to date", Role::Accent),
            Some(n) => Span::new(format!("{n} pending"), Role::Warn),
            None => unknown(),
        }],
    ));
    out.push(row(
        "backup",
        vec![match (&v.backup, v.at_ms) {
            (None, _) => unknown(),
            (Some(BackupView { date: None, .. }), _) => Span::new("none yet", Role::Warn),
            (Some(b), at) => {
                let date = b.date.clone().unwrap_or_default();
                match (b.modified_ms, at) {
                    (Some(m), Some(at)) if at >= m => {
                        let ms = at - m;
                        // the nightly job runs once a day: over 36 h is late
                        let role = if ms > 36 * 3_600_000 {
                            Role::Warn
                        } else {
                            Role::Accent
                        };
                        Span::new(format!("{} ago · {date}", age(ms)), role)
                    }
                    _ => Span::new(date, Role::Text),
                }
            }
        }],
    ));
    out.push(row(
        "devices",
        vec![match v.devices {
            None => unknown(),
            Some(0) => Span::new("none configured", Role::TextMuted),
            Some(n) => Span::new(format!("{n} configured"), Role::Text),
        }],
    ));
    out.push(row(
        "know",
        vec![match v.knowledge_built {
            None => unknown(),
            Some(false) => Span::new("not built yet", Role::TextMuted),
            Some(true) => Span::new("built", Role::Accent),
        }],
    ));
    if !v.top_cpu.is_empty() || !v.top_mem.is_empty() {
        out.push(vec![]);
        out.push(vec![Span::new("top by CPU", Role::TextDim)]);
        if v.top_cpu.is_empty() {
            out.push(vec![Span::new("  measuring…", Role::TextMuted)]);
        }
        out.extend(v.top_cpu.iter().take(3).map(|p| proc_row(p, true)));
        out.push(vec![Span::new("top by RAM", Role::TextDim)]);
        out.extend(v.top_mem.iter().take(2).map(|p| proc_row(p, false)));
    }
    out
}

/// What the panel says when there is nothing to draw yet.
fn waiting(link: &Link) -> String {
    match link {
        Link::NotConfigured => "no connector · add [connectors.arcade] to flynnos.toml".to_string(),
        Link::Connecting => "connecting to ARCADE…".to_string(),
        Link::Up { .. } => "waiting for the first reading…".to_string(),
        Link::Down { reason } => format!("no data · ARCADE unreachable · {reason}"),
    }
}

/// The System · ARCADE lens (RECOGNIZER).
pub struct SystemLens {
    pub(crate) shared: Arc<Shared>,
    /// The target whose details are open.
    pub(crate) detail: Option<String>,
}

const OV_UP: &str = "system.up";

impl Lens for SystemLens {
    fn id(&self) -> &'static str {
        "system"
    }

    fn register(
        &self,
        r: &mut flynnos_ui_core::Registrar<'_>,
    ) -> Result<(), flynnos_ui_core::RegistryError> {
        r.screen("arcade", "System · ARCADE");
        for (i, c) in UP_LETTERS.iter().enumerate() {
            r.action(
                Action::new(
                    &format!("system.up.{}", c.to_ascii_lowercase()),
                    &format!("System: details of Up line {}", i + 1),
                )
                .key(&c.to_string())
                .scope(Scope::panel("system")),
            )?;
        }
        r.action(
            Action::new("system.up.close", "System: close the Up details")
                .key("q")
                .scope(Scope::overlay(OV_UP)),
        )
    }

    fn run(&mut self, action: &ActionId) -> LensOutcome {
        let a = action.as_str();
        if a == "system.up.close" {
            return LensOutcome::CloseOverlay;
        }
        let Some(c) = a.strip_prefix("system.up.").and_then(|l| l.chars().next()) else {
            return LensOutcome::None;
        };
        let Some(i) = UP_LETTERS.iter().position(|x| x.to_ascii_lowercase() == c) else {
            return LensOutcome::None;
        };
        let id = self.shared.read(|s| {
            s.system
                .value
                .as_ref()
                .and_then(|v| v.up.as_ref())
                .and_then(|l| l.get(i))
                .map(|t| t.id.clone())
        });
        match id {
            Some(id) => {
                self.detail = Some(id);
                LensOutcome::OpenOverlay(OV_UP.to_string())
            }
            None => LensOutcome::Message(format!("no Up line {}", i + 1)),
        }
    }

    fn overlay_body(&self, overlay: &str) -> Option<Body> {
        if overlay != OV_UP {
            return None;
        }
        let id = self.detail.as_deref()?;
        self.shared.read(|s| {
            s.system
                .value
                .as_ref()?
                .up
                .as_ref()?
                .iter()
                .find(|t| t.id == id)
                .map(|t| Body::Text(up_details(t)))
        })
    }

    fn overlay_alive(&self, overlay: &str) -> bool {
        overlay != OV_UP || self.overlay_body(overlay).is_some()
    }

    fn overlay_closed(&mut self, overlay: &str) {
        if overlay == OV_UP {
            self.detail = None;
        }
    }

    fn panel_body(&self, panel: PanelId) -> Option<Body> {
        if panel != PanelId::SYSTEM {
            return None;
        }
        Some(self.shared.read(|s| match &s.system.value {
            None => Body::Empty(match &s.system.error {
                Some(e) => format!("no data · {e}"),
                None => waiting(&s.link),
            }),
            Some(v) => {
                let mut l = Vec::new();
                // Old data stays up, marked, so a dropped link is never a
                // quiet lie.
                match (&s.link, s.system.age_s()) {
                    (Link::Down { reason }, _) => l.push(vec![Span::new(
                        format!("▲ link down · {reason} · showing the last reading"),
                        Role::Warn,
                    )]),
                    (_, Some(a)) if a > 20 => l.push(vec![Span::new(
                        format!("▲ last reading {a}s ago"),
                        Role::Warn,
                    )]),
                    _ => {}
                }
                l.extend(lines(v));
                Body::Text(l)
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn server_text_is_cleaned_at_the_boundary() {
        let mut f = fixtures::system_fields();
        f["os"]["name"] = json!("Evil\u{1b}[2J\u{202e}OS");
        f["net"][0]["name"] = json!("eth\u{7}0");
        let v = SystemView::parse(&f);
        assert_eq!(v.os.as_deref(), Some("Evil[2JOS · aarch64"));
        assert_eq!(v.net[0].0, "eth0");
    }

    fn text_of(v: &SystemView) -> String {
        lines(v)
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn real_data_fills_the_rows() {
        let t = text_of(&SystemView::parse(&fixtures::system_fields()));
        for want in [
            "updates 7 pending",
            "backup  14h ago · 2026-12-05",
            "devices 2 configured",
            "know    not built yet",
            "top by CPU",
            "  flynnos-mcp     12%  180M",
            "top by RAM",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
    }

    #[test]
    fn empty_states_are_honest() {
        let mut f = fixtures::system_fields();
        f["updates"] = json!({"pending": 0});
        f["backup"] = json!({"date": null, "modified_ms": null});
        f["devices"] = json!({"configured": 0});
        f["top_processes"] = json!({"total": 5, "by_cpu": [], "by_mem": [
            {"name": "x", "cpu_pct": 0.0, "rss_bytes": 2048}]});
        let t = text_of(&SystemView::parse(&f));
        for want in [
            "up to date",
            "none yet",
            "none configured",
            "measuring…",
            "  x                2K",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
        // nothing readable on this box: dots, not zeros
        for k in ["updates", "backup", "devices", "top_processes"] {
            f[k] = Value::Null;
        }
        let t = text_of(&SystemView::parse(&f));
        for want in ["updates …", "backup  …", "devices …"] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
        assert!(!t.contains("top by"), "{t}");
    }

    #[test]
    fn an_old_backup_is_flagged_and_text_is_cleaned() {
        let mut f = fixtures::system_fields();
        f["backup"]["modified_ms"] = json!(1_800_000_000_000u64 - 3 * 86_400_000);
        f["top_processes"]["by_cpu"][0]["name"] = json!("bad\u{1b}[2J\u{202e}name");
        let v = SystemView::parse(&f);
        assert_eq!(v.top_cpu[0].name, "bad[2Jname");
        let b = lines(&v)
            .into_iter()
            .find(|l| l.first().is_some_and(|s| s.text.starts_with("backup")))
            .unwrap();
        assert_eq!(b[1].text, "3d ago · 2026-12-05");
        assert_eq!(b[1].role, Role::Warn);
    }

    fn up_fields() -> Value {
        json!({"worst": "down", "checked": 4, "off": 1, "targets": [
            {"id": "nuc", "name": "NUC", "state": "down", "word": "Down", "important": false,
             "why": "connection refused", "failed_level": "reachable", "seen_s_ago": 240, "checked_s_ago": 3},
            {"id": "ha-yellow", "name": "HA Yellow", "state": "up", "word": "Up", "important": true,
             "latency_ms": 18, "version": "2026.12.1", "checked_s_ago": 2, "seen_s_ago": 2, "changed_s_ago": 7200},
            {"id": "solar", "name": "Solar Pi", "state": "key_failed", "word": "Key failed",
             "why": "token refused", "seen_s_ago": 30},
            {"id": "mac", "name": "MacBook A", "state": "stale", "word": "Stale",
             "why": "last good reading 12m ago", "seen_s_ago": 5},
            {"id": "pikvm", "name": "PiKVM", "state": "off", "word": "Off"}
        ]})
    }

    #[test]
    fn the_up_list_has_one_line_per_target_worst_first() {
        let mut f = fixtures::system_fields();
        f["up"] = up_fields();
        let t = text_of(&SystemView::parse(&f));
        for want in [
            "B ● NUC · Down · connection refused · seen 4m ago",
            "E ● HA Yellow · Up · 18 ms · just now",
            "I ● Solar Pi · Key failed · token refused · seen 30s ago",
            "N ● MacBook A · Stale · last good reading 12m ago · seen just now",
            "Q ○ PiKVM · Off",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
        // it sits under the status lines and above the updates row
        let (up, upd) = (t.find("B ● NUC").unwrap(), t.find("updates").unwrap());
        assert!(t.find("net").unwrap() < up && up < upd, "{t}");
        // colours say the state
        let l = lines(&SystemView::parse(&f));
        let role = |name: &str| {
            l.iter()
                .find(|l| l.iter().any(|s| s.text.contains(name)))
                .unwrap()[1]
                .role
        };
        assert_eq!(role("NUC"), Role::Danger);
        assert_eq!(role("HA Yellow"), Role::Accent);
        assert_eq!(role("MacBook"), Role::Warn);
        assert_eq!(role("PiKVM"), Role::TextMuted);
    }

    #[test]
    fn no_up_list_draws_nothing_and_server_text_is_cleaned() {
        let mut f = fixtures::system_fields();
        assert!(SystemView::parse(&f).up.is_none());
        assert!(!text_of(&SystemView::parse(&f)).contains("Up\n"));
        f["up"] = json!({"targets": []});
        assert!(!text_of(&SystemView::parse(&f)).contains("\nUp\n"));
        f["up"] = json!({"targets": [{"id": "x", "name": "Ev\u{1b}[2Jil", "state": "down",
            "word": "Down", "why": "bad\u{202e}text"}]});
        let v = SystemView::parse(&f);
        let t = &v.up.as_ref().unwrap()[0];
        assert_eq!(
            (t.name.as_str(), t.why.as_deref()),
            ("Ev[2Jil", Some("badtext"))
        );
    }

    #[test]
    fn a_letter_opens_the_details_and_q_closes_them() {
        let shared = Arc::new(Shared::new(Link::NotConfigured));
        let mut f = fixtures::system_fields();
        f["up"] = up_fields();
        shared.update(|s| s.system.set(SystemView::parse(&f)));
        let mut lens = SystemLens {
            shared,
            detail: None,
        };
        // letter e is the second line: HA Yellow
        let out = lens.run(&ActionId::from("system.up.e"));
        assert!(matches!(out, LensOutcome::OpenOverlay(ref o) if o == "system.up"));
        let Some(Body::Text(body)) = lens.overlay_body("system.up") else {
            panic!("no body")
        };
        let text: String = body
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for want in [
            "HA Yellow ● Up",
            "version 2026.12.1",
            "changed 2h ago",
            "latency 18 ms",
            "get @health/ha-yellow",
        ] {
            assert!(text.contains(want), "missing {want:?} in:\n{text}");
        }
        assert!(lens.overlay_alive("system.up"));
        assert!(matches!(
            lens.run(&ActionId::from("system.up.close")),
            LensOutcome::CloseOverlay
        ));
        lens.overlay_closed("system.up");
        assert!(!lens.overlay_alive("system.up"));
        // a letter past the end of the list says so
        assert!(matches!(
            lens.run(&ActionId::from("system.up.y")),
            LensOutcome::Message(_)
        ));
    }

    #[test]
    fn ages_use_one_unit() {
        assert_eq!(age(5_000), "5s");
        assert_eq!(age(10 * 60_000), "10m");
        assert_eq!(age(14 * 3_600_000), "14h");
        assert_eq!(age(3 * 86_400_000), "3d");
    }
}
