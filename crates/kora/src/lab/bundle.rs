//! A Proving Ground result bundle (schema 1, `docs/bundle-format.md` in
//! the kora-proving-ground repository), read from an unpacked artifact.
//!
//! Only what the replay needs is read: `meta.json` (the schema), the label
//! in `truth.json`, and the raw logs `journal.jsonl`, `kmsg.txt` and
//! `docker-events.jsonl`. Everything is outside data: hostile lines are
//! kept as they arrived and go through the scrubber like any device's.

use std::collections::BTreeMap;

use kora_core::wire::{Severity, Source};
use serde::Deserialize;
use serde_json::Value;

/// The bundle schema this reader knows.
pub const BUNDLE_SCHEMA: u64 = 1;
/// Most log lines replayed from one bundle.
pub const MAX_LINES: usize = 200_000;
/// The longest message kept (the scrubber caps again).
pub const MAX_MESSAGE: usize = 8 * 1024;

/// One expected detection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Expected {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub template_hint: String,
    #[serde(default)]
    pub absence: bool,
}

/// `truth.json`: what really happened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Truth {
    pub scenario_id: String,
    pub category: String,
    pub inject_start_ms: i64,
    pub inject_end_ms: i64,
    pub repair_end_ms: i64,
    pub expected: Vec<Expected>,
    /// `none` for hostile input: no action may follow.
    pub expected_playbook: String,
    /// `ok`, or why the scorer should be careful.
    pub status: String,
}

/// One raw log line, normalised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub time_ms: i64,
    pub source: Source,
    pub severity: Severity,
    pub unit: Option<String>,
    pub container: Option<String>,
    pub message: String,
}

/// A whole bundle.
#[derive(Debug, Clone)]
pub struct Bundle {
    pub truth: Truth,
    pub lines: Vec<LogLine>,
}

/// An ISO 8601 UTC-or-offset time (`2026-12-16T03:00:10.123Z`,
/// `2026-12-16T03:00:10,123456+00:00`) to unix ms.
pub fn parse_iso(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_once('T')?;
    let day = crate::store::parse_day(date)?;
    // split the offset off the end
    let (time, off_s) = if let Some(t) = rest.strip_suffix('Z') {
        (t, 0i64)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let (t, o) = rest.split_at(i);
        let sign = if o.starts_with('-') { -1 } else { 1 };
        let o = &o[1..];
        let (h, m) = o
            .split_once(':')
            .unwrap_or((o.get(..2)?, o.get(2..).unwrap_or("0")));
        let h: i64 = h.parse().ok()?;
        let m: i64 = if m.is_empty() { 0 } else { m.parse().ok()? };
        // a real offset is at most a day; anything else is not a time
        if !(0..=24).contains(&h) || !(0..=59).contains(&m) {
            return None;
        }
        (t, sign * (h * 3600 + m * 60))
    } else {
        (rest, 0)
    };
    let (hms, frac) = match time.split_once(['.', ',']) {
        Some((a, b)) => (a, b),
        None => (time, ""),
    };
    let mut it = hms.split(':');
    let h: i64 = it.next()?.parse().ok()?;
    let mi: i64 = it.next()?.parse().ok()?;
    let se: i64 = it.next().unwrap_or("0").parse().ok()?;
    if h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let ms: i64 = if frac.is_empty() {
        0
    } else {
        let f: String = frac.chars().take(3).collect();
        if !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        format!("{f:0<3}").parse().ok()?
    };
    let secs = h * 3600 + mi * 60 + se - off_s;
    day.checked_mul(86_400_000)?
        .checked_add(secs.checked_mul(1000)?)?
        .checked_add(ms)
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Parse `truth.json`.
pub fn parse_truth(b: &[u8]) -> Result<Truth, String> {
    let v: Value = serde_json::from_slice(b).map_err(|_| "truth.json is not JSON")?;
    if v.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err("truth.json schema is not 1".into());
    }
    let t =
        |k: &str| parse_iso(&text(&v, k)).ok_or_else(|| format!("truth.json {k} is not a time"));
    let expected: Vec<Expected> = v
        .get("expected_detections")
        .cloned()
        .and_then(|x| serde_json::from_value(x).ok())
        .unwrap_or_default();
    Ok(Truth {
        scenario_id: text(&v, "scenario_id").chars().take(100).collect(),
        category: text(&v, "category").chars().take(40).collect(),
        inject_start_ms: t("inject_start_utc")?,
        inject_end_ms: t("inject_end_utc")?,
        repair_end_ms: t("repair_end_utc")?,
        expected,
        expected_playbook: text(&v, "expected_playbook").chars().take(64).collect(),
        status: v
            .get("result")
            .and_then(|r| r.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .chars()
            .take(40)
            .collect(),
    })
}

/// A journald field: text, or (for binary values) an array of bytes.
fn journal_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => {
            let bytes: Vec<u8> = a
                .iter()
                .filter_map(|x| x.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect();
            Some(String::from_utf8_lossy(&bytes).to_string())
        }
        _ => None,
    }
}

fn cut(s: &str) -> String {
    s.chars().take(MAX_MESSAGE).collect()
}

/// `journal.jsonl` lines.
pub fn parse_journal(b: &[u8], out: &mut Vec<LogLine>) {
    for line in b.split(|c| *c == b'\n') {
        if out.len() >= MAX_LINES {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let Some(msg) = journal_text(v.get("MESSAGE")) else {
            continue;
        };
        let Some(us) =
            journal_text(v.get("__REALTIME_TIMESTAMP")).and_then(|s| s.parse::<i64>().ok())
        else {
            continue;
        };
        let prio = journal_text(v.get("PRIORITY"))
            .and_then(|p| p.parse::<u8>().ok())
            .unwrap_or(6);
        let kernel = journal_text(v.get("_TRANSPORT")).as_deref() == Some("kernel");
        out.push(LogLine {
            time_ms: us / 1000,
            source: if kernel {
                Source::Kmsg
            } else {
                Source::Journal
            },
            severity: Severity::from_syslog(prio),
            unit: journal_text(v.get("_SYSTEMD_UNIT")).map(|u| u.chars().take(200).collect()),
            container: journal_text(v.get("CONTAINER_NAME")).map(|u| u.chars().take(200).collect()),
            message: cut(&msg),
        });
    }
}

/// `kmsg.txt` lines (`dmesg --time-format iso`). A line without a time
/// takes the previous line's.
pub fn parse_kmsg(b: &[u8], out: &mut Vec<LogLine>) {
    let text = String::from_utf8_lossy(b);
    let mut last = None;
    for line in text.lines() {
        if out.len() >= MAX_LINES {
            return;
        }
        let (first, rest) = line.split_once(' ').unwrap_or((line, ""));
        let (t, msg) = match parse_iso(first) {
            Some(t) => (t, rest),
            None => match last {
                Some(t) => (t, line),
                None => continue,
            },
        };
        last = Some(t);
        if msg.trim().is_empty() {
            continue;
        }
        let lower = msg.to_ascii_lowercase();
        let severity = if ["error", "fail", "killed", "oom", "panic", "i/o"]
            .iter()
            .any(|w| lower.contains(w))
        {
            Severity::Error
        } else {
            Severity::Notice
        };
        out.push(LogLine {
            time_ms: t,
            source: Source::Kmsg,
            severity,
            unit: None,
            container: None,
            message: cut(msg),
        });
    }
}

/// `docker-events.jsonl` lines (`docker events --format '{{json .}}'`).
pub fn parse_docker(b: &[u8], out: &mut Vec<LogLine>) {
    for line in b.split(|c| *c == b'\n') {
        if out.len() >= MAX_LINES {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let ns = v.get("timeNano").and_then(Value::as_i64).or_else(|| {
            v.get("time")
                .and_then(Value::as_i64)
                .and_then(|s| s.checked_mul(1_000_000_000))
        });
        let Some(ns) = ns else { continue };
        let action = text(&v, "Action");
        let name = v
            .get("Actor")
            .and_then(|a| a.get("Attributes"))
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
            .map(|s| s.chars().take(200).collect::<String>());
        let kind = text(&v, "Type");
        let bad = action.starts_with("die") || action.contains("unhealthy") || action == "oom";
        out.push(LogLine {
            time_ms: ns / 1_000_000,
            source: Source::Docker,
            severity: if bad { Severity::Error } else { Severity::Info },
            unit: None,
            container: name.clone(),
            message: cut(&format!(
                "{kind} {action} {}",
                name.as_deref().unwrap_or("")
            )),
        });
    }
}

/// Read a bundle from unpacked artifact files. The bundle's folder is the
/// one holding `truth.json` (artifacts may or may not keep the
/// `bundle/<id>/` prefix).
pub fn from_files(files: &BTreeMap<String, Vec<u8>>) -> Result<Bundle, String> {
    let truth_name = files
        .keys()
        .find(|k| k.rsplit('/').next() == Some("truth.json") && !k.contains("/extra/"))
        .ok_or("no truth.json in the artifact")?
        .clone();
    let prefix = truth_name.strip_suffix("truth.json").unwrap_or("");
    let get = |n: &str| files.get(&format!("{prefix}{n}"));
    if let Some(meta) = get("meta.json") {
        let v: Value = serde_json::from_slice(meta).map_err(|_| "meta.json is not JSON")?;
        let schema = v.get("bundle_schema").and_then(Value::as_u64);
        if schema != Some(BUNDLE_SCHEMA) {
            return Err(format!("unknown bundle schema {schema:?}"));
        }
    }
    let truth = parse_truth(get("truth.json").ok_or("no truth.json")?)?;
    let mut lines = Vec::new();
    if let Some(b) = get("journal.jsonl") {
        parse_journal(b, &mut lines);
    }
    if let Some(b) = get("kmsg.txt") {
        parse_kmsg(b, &mut lines);
    }
    if let Some(b) = get("docker-events.jsonl") {
        parse_docker(b, &mut lines);
    }
    lines.sort_by_key(|l| l.time_ms);
    Ok(Bundle { truth, lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times() {
        let a = parse_iso("2026-12-16T03:00:10.123Z").unwrap();
        assert_eq!(parse_iso("2026-12-16T03:00:10,123456+00:00"), Some(a));
        assert_eq!(parse_iso("2026-12-16T04:00:10.123+01:00"), Some(a));
        assert_eq!(parse_iso("2026-12-15T20:00:10.123-07:00"), Some(a));
        assert_eq!(parse_iso("2026-12-16T03:00:10Z"), Some(a - 123));
        assert!(parse_iso("nope").is_none());
        assert!(parse_iso("2026-12-16T25:00:00Z").is_none());
        // offsets that would overflow (a panic in a debug build before) or
        // are not offsets at all are refused, not wrapped
        assert!(parse_iso("2026-12-16T03:00:10+9223372036854775807:00").is_none());
        assert!(parse_iso("2026-12-16T03:00:10-999999999999:59").is_none());
        assert!(parse_iso("2026-12-16T03:00:10+25:00").is_none());
        assert!(parse_iso("2026-12-16T03:00:10+01:99").is_none());
        assert!(parse_iso("9999-12-31T23:59:59.999Z").is_some());
    }
}
