//! The System · ARCADE panel (RECOGNIZER): `get {ids:["@system"], view:"full"}`
//! parsed into a [`SystemView`] and drawn as lines of themed spans.
//!
//! The panel shows only what RECOGNIZER collected. Fields it does not collect
//! yet (`not_collected`: updates, top processes, devices, knowledge, backup,
//! plugins) are named in one quiet line, never faked.

use crate::client::{LinkError, McpClient};
use crate::state::{Link, Shared};
use crate::text::clean;
use flynnos_ui_core::view::Line;
use flynnos_ui_core::{Body, Lens, PanelId, Role, Span};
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
}

impl Lens for SystemLens {
    fn id(&self) -> &'static str {
        "system"
    }

    fn register(
        &self,
        r: &mut flynnos_ui_core::Registrar<'_>,
    ) -> Result<(), flynnos_ui_core::RegistryError> {
        r.screen("arcade", "System · ARCADE");
        Ok(())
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
}
