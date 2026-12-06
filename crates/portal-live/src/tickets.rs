//! The Tickets panel: counts by lane, what waits on Flynn, what is coming due.
//!
//! Two reads per poll, both through the existing tools:
//! - `brief`: needs-Flynn rows and totals, overdue and open counts, and the
//!   ledger's idea of today (so a Mac with a wrong clock cannot call a ticket
//!   late);
//! - `find` with one `count_only` query per lane, plus the open tickets that
//!   have a due date.

use crate::client::{LinkError, McpClient};
use crate::state::{Link, Shared};
use crate::text::clean;
use flynnos_ui_core::view::Line;
use flynnos_ui_core::{Body, Lens, PanelId, Role, Span};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// One ticket row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub title: String,
    /// Days since 1970-01-01, when the ticket has a due date.
    pub due: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketsView {
    pub needs_flynn: u64,
    pub late: u64,
    pub blocked: u64,
    pub doing: u64,
    pub todo: u64,
    pub open: u64,
    /// Today in the ledger's home zone, as days since 1970-01-01.
    ///
    /// `None` when the server sent none: the due column then shows `?`.
    pub today: Option<i64>,
    pub waiting: Vec<Row>,
    /// Open tickets with a due date, soonest first.
    pub coming: Vec<Row>,
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` (proleptic Gregorian).
pub fn days_from_date(s: &str) -> Option<i64> {
    let s = s.get(..10)?;
    let (y, m, d) = (
        s.get(0..4)?.parse::<i64>().ok()?,
        s.get(5..7)?.parse::<i64>().ok()?,
        s.get(8..10)?.parse::<i64>().ok()?,
    );
    if s.as_bytes()[4] != b'-'
        || s.as_bytes()[7] != b'-'
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
    {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

const WEEKDAYS: [&str; 7] = ["thu", "fri", "sat", "sun", "mon", "tue", "wed"];
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// `-2d`, `today`, `tmrw`, `tue` (within a week), else `dec 14`.
pub fn due_label(due: i64, today: i64) -> (String, Role) {
    let diff = due - today;
    match diff {
        i64::MIN..=-1 => (format!("-{}d", -diff), Role::Danger),
        0 => ("today".into(), Role::Warn),
        1 => ("tmrw".into(), Role::Text),
        2..=6 => (WEEKDAYS[due.rem_euclid(7) as usize].into(), Role::Text),
        _ => {
            // civil date from days (inverse of days_from_date)
            let z = due + 719_468;
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            (format!("{} {d}", MONTHS[(m - 1) as usize]), Role::Text)
        }
    }
}

fn rows(v: &Value, title_key: &str) -> Vec<Row> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    Some(Row {
                        id: clean(r["id"].as_str()?),
                        title: clean(r[title_key].as_str().unwrap_or("")),
                        due: r["due"].as_str().and_then(days_from_date),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

impl TicketsView {
    /// From the `brief` reply and the `find` reply (lane counts first, due list last).
    pub fn parse(brief: &Value, find: &Value) -> TicketsView {
        let lane = |name: &str| {
            find["results"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["label"] == name))
                .and_then(|r| r["counts"]["total"].as_u64())
                .unwrap_or(0)
        };
        let mut coming = find["results"]
            .as_array()
            .and_then(|a| a.iter().find(|r| r["label"] == "due"))
            .map(|r| rows(&r["rows"], "subject"))
            .unwrap_or_default();
        coming.retain(|r| r.due.is_some());
        coming.sort_by(|a, b| a.due.cmp(&b.due).then_with(|| a.id.cmp(&b.id)));
        TicketsView {
            needs_flynn: brief["needs_flynn_total"].as_u64().unwrap_or(0),
            late: brief["overdue_total"].as_u64().unwrap_or(0),
            blocked: lane("blocked_waiting"),
            doing: lane("in_progress"),
            todo: lane("todo"),
            open: brief["counts"]
                .as_object()
                .map(|m| m.values().filter_map(|k| k["open"].as_u64()).sum())
                .unwrap_or(0),
            today: brief["today"].as_str().and_then(days_from_date),
            waiting: rows(&brief["needs_flynn"], "title"),
            coming,
        }
    }
}

/// The poll job.
pub fn poll(client: &mut McpClient, shared: &Shared) -> Result<String, LinkError> {
    let t = Duration::from_secs(10);
    let r = (|| {
        let brief = client.call("brief", json!({"limit": 10}), t)?;
        let mut qs: Vec<Value> = ["blocked_waiting", "todo", "in_progress"]
            .iter()
            .map(|l| json!({"filter": {"lane": l}, "count_only": true, "label": l}))
            .collect();
        qs.push(json!({
            "label": "due", "state": "open", "filter": {"due": {"exists": true}},
            "fields": ["subject", "due"], "limit": 200
        }));
        let find = client.call("find", json!({"queries": qs, "max_bytes": 60000}), t)?;
        Ok::<_, LinkError>(TicketsView::parse(&brief, &find))
    })();
    match r {
        Ok(v) => {
            let d = format!("{} open · {} need Flynn", v.open, v.needs_flynn);
            shared.update(|s| s.tickets.set(v));
            Ok(d)
        }
        Err(e @ LinkError::Tool(..)) => {
            shared.update(|s| s.tickets.fail(e.to_string()));
            Err(e)
        }
        Err(e) => Err(e),
    }
}

/// Inner width the layout is drawn for (the panel is about this wide).
const W: usize = 33;

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn item(left: Span, title: &str, id: &str, role: Role) -> Line {
    let room = W.saturating_sub(left.text.chars().count() + id.chars().count() + 2);
    let t = clip(title, room);
    let pad = " ".repeat(
        W.saturating_sub(left.text.chars().count() + t.chars().count() + id.chars().count())
            .max(1),
    );
    vec![
        left,
        Span::new(t, role),
        Span::new(pad, Role::Text),
        Span::new(id.to_string(), Role::TextMuted),
    ]
}

/// The panel's lines.
pub fn lines(v: &TicketsView, age_s: Option<u64>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let tiles = [
        ("FLYNN", v.needs_flynn, Role::Warn),
        ("LATE", v.late, Role::Danger),
        ("BLOCK", v.blocked, Role::Text),
        ("DOING", v.doing, Role::Text),
        ("TODO", v.todo, Role::Text),
    ];
    out.push(
        tiles
            .iter()
            .map(|(_, n, role)| {
                let r = if *n > 0 { *role } else { Role::TextDim };
                Span::bold(format!("{n:^6}"), r)
            })
            .collect(),
    );
    out.push(
        tiles
            .iter()
            .map(|(l, _, _)| Span::new(format!("{l:^6}"), Role::TextDim))
            .collect(),
    );
    out.push(vec![]);

    if !v.waiting.is_empty() {
        out.push(vec![Span::bold(
            format!("▲ WAITING ON FLYNN · {}", v.needs_flynn),
            Role::Warn,
        )]);
        for r in v.waiting.iter().take(4) {
            out.push(item(
                Span::new("  ", Role::Warn),
                &r.title,
                &r.id,
                Role::Warn,
            ));
        }
        out.push(vec![]);
    }
    out.push(vec![Span::new(
        format!("COMING UP · {} open", v.open),
        Role::TextDim,
    )]);
    if v.coming.is_empty() {
        out.push(vec![Span::new("nothing has a due date", Role::TextMuted)]);
    }
    for r in v.coming.iter().take(8) {
        // Without the ledger's own "today" no date is called late or soon:
        // better a `?` than a wrong word from the Mac's clock.
        let (label, role) = match (r.due, v.today) {
            (Some(d), Some(t)) => due_label(d, t),
            _ => ("?".to_string(), Role::TextMuted),
        };
        out.push(item(
            Span::new(format!("{label:<6}"), role),
            &r.title,
            &r.id,
            Role::Text,
        ));
    }
    if let Some(a) = age_s {
        out.push(vec![]);
        out.push(vec![Span::new(format!("synced {a}s ago"), Role::TextMuted)]);
    }
    out
}

pub struct TicketsLens {
    pub(crate) shared: Arc<Shared>,
}

impl Lens for TicketsLens {
    fn id(&self) -> &'static str {
        "tickets"
    }

    fn register(
        &self,
        r: &mut flynnos_ui_core::Registrar<'_>,
    ) -> Result<(), flynnos_ui_core::RegistryError> {
        r.screen("summary", "Tickets summary");
        Ok(())
    }

    fn panel_body(&self, panel: PanelId) -> Option<Body> {
        if panel != PanelId::TICKETS {
            return None;
        }
        Some(self.shared.read(|s| match &s.tickets.value {
            None => Body::Empty(match (&s.tickets.error, &s.link) {
                (Some(e), _) => format!("no data · {e}"),
                (_, Link::NotConfigured) => "no connector · see the System panel".into(),
                (_, Link::Down { .. }) => "no data · ARCADE unreachable".into(),
                _ => "reading tickets…".into(),
            }),
            Some(v) => {
                let mut l = Vec::new();
                if matches!(s.link, Link::Down { .. }) {
                    l.push(vec![Span::new("▲ link down · last reading", Role::Warn)]);
                }
                l.extend(lines(v, s.tickets.age_s()));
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
    fn dates() {
        assert_eq!(days_from_date("1970-01-01"), Some(0));
        assert_eq!(days_from_date("2026-12-06"), Some(20_793));
        assert_eq!(days_from_date("2024-02-29"), Some(19_782));
        assert_eq!(days_from_date("2026-13-01"), None);
        assert_eq!(days_from_date("nope"), None);
        let today = days_from_date("2026-12-06").unwrap(); // a Sunday
        let l = |d: &str| due_label(days_from_date(d).unwrap(), today).0;
        assert_eq!(l("2026-12-04"), "-2d");
        assert_eq!(l("2026-12-06"), "today");
        assert_eq!(l("2026-12-07"), "tmrw");
        assert_eq!(l("2026-12-08"), "tue");
        assert_eq!(l("2026-12-12"), "sat");
        assert_eq!(l("2026-12-14"), "dec 14");
        assert_eq!(l("2027-01-02"), "jan 2");
    }

    #[test]
    fn parses_the_real_shapes() {
        let v = TicketsView::parse(&fixtures::brief_reply(), &fixtures::find_reply());
        assert_eq!(
            (v.needs_flynn, v.late, v.blocked, v.doing, v.todo, v.open),
            (2, 3, 1, 5, 23, 34)
        );
        assert_eq!(v.waiting.len(), 2);
        // soonest first, ties by id, rows without a date dropped
        let ids: Vec<&str> = v.coming.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["FT-3", "FT-1", "FT-2", "FT-4"]);
    }

    #[test]
    fn without_a_today_the_due_column_says_question_mark() {
        let mut brief = fixtures::brief_reply();
        brief.as_object_mut().unwrap().remove("today");
        let v = TicketsView::parse(&brief, &fixtures::find_reply());
        assert_eq!(v.today, None);
        let t: Vec<String> = lines(&v, None)
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect();
        let all = t.join("\n");
        assert!(all.contains("?     Solar charger"), "{all}");
        assert!(
            !all.contains("-2d") && !all.contains("today") && !all.contains("tue"),
            "{all}"
        );
    }

    #[test]
    fn control_characters_from_the_server_are_dropped() {
        let mut brief = fixtures::brief_reply();
        brief["needs_flynn"][0]["title"] = serde_json::json!("Pay\u{1b}[2J \u{202e}evil");
        let v = TicketsView::parse(&brief, &fixtures::find_reply());
        assert_eq!(v.waiting[0].title, "Pay[2J evil");
    }

    #[test]
    fn panel_text() {
        let v = TicketsView::parse(&fixtures::brief_reply(), &fixtures::find_reply());
        let t: Vec<String> = lines(&v, Some(4))
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect();
        let all = t.join("\n");
        assert!(t[0].contains(" 2 ") && t[0].contains("23"), "{all}");
        assert!(t[1].contains("FLYNN") && t[1].contains("TODO"), "{all}");
        for want in [
            "▲ WAITING ON FLYNN · 2",
            "Approve freezer import",
            "COMING UP · 34 open",
            "-2d",
            "Kia oil change",
            "FT-3",
            "tue",
            "synced 4s ago",
        ] {
            assert!(all.contains(want), "missing {want:?}\n{all}");
        }
        // every line fits the panel the layout is drawn for
        for l in &t {
            assert!(
                l.chars().count() <= 34,
                "too wide ({}): {l:?}",
                l.chars().count()
            );
        }
    }
}
