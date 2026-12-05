//! Structured logs: one line per event on stderr, as JSON (default) or plain
//! text. stderr is where launchd (to the log file) and systemd (to the
//! journal) collect them. No dependencies: the timestamp and the JSON escaping
//! are written out here.

use std::fmt;
use std::io::Write;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "error" => Some(Level::Error),
            "warn" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" => Some(Level::Debug),
            _ => None,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Text,
}

impl Format {
    pub fn parse(s: &str) -> Option<Format> {
        match s {
            "json" => Some(Format::Json),
            "text" => Some(Format::Text),
            _ => None,
        }
    }
}

static LOGGER: OnceLock<(Level, Format)> = OnceLock::new();

/// Set the level and format for the process. The first call wins.
pub fn init(level: Level, format: Format) {
    let _ = LOGGER.set((level, format));
}

fn settings() -> (Level, Format) {
    LOGGER.get().copied().unwrap_or((Level::Info, Format::Text))
}

/// Write one event. `fields` are extra key/value pairs.
pub fn log(level: Level, msg: &str, fields: &[(&str, &str)]) {
    let (max, format) = settings();
    if level > max {
        return;
    }
    let line = format_line(format, &rfc3339_now(), level, msg, fields);
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{line}");
}

pub fn error(msg: &str, fields: &[(&str, &str)]) {
    log(Level::Error, msg, fields)
}
pub fn warn(msg: &str, fields: &[(&str, &str)]) {
    log(Level::Warn, msg, fields)
}
pub fn info(msg: &str, fields: &[(&str, &str)]) {
    log(Level::Info, msg, fields)
}
pub fn debug(msg: &str, fields: &[(&str, &str)]) {
    log(Level::Debug, msg, fields)
}

/// Render one event as a line (no newline). Pure.
pub fn format_line(
    format: Format,
    ts: &str,
    level: Level,
    msg: &str,
    fields: &[(&str, &str)],
) -> String {
    match format {
        Format::Json => {
            let mut s = format!(
                "{{\"ts\":\"{ts}\",\"level\":\"{level}\",\"msg\":{}",
                json_string(msg)
            );
            for (k, v) in fields {
                s.push(',');
                s.push_str(&json_string(k));
                s.push(':');
                s.push_str(&json_string(v));
            }
            s.push('}');
            s
        }
        Format::Text => {
            let mut s = format!("{ts} {:<5} {msg}", level.as_str().to_uppercase());
            for (k, v) in fields {
                s.push(' ');
                s.push_str(k);
                s.push('=');
                if v.is_empty() || v.chars().any(|c| c.is_whitespace() || c == '"') {
                    s.push_str(&json_string(v));
                } else {
                    s.push_str(v);
                }
            }
            s
        }
    }
}

/// A JSON string literal, with quotes.
pub fn json_string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ` for a time in ms since 1970 UTC. Pure.
pub fn rfc3339(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let milli = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{milli:03}Z",
        tod / 3600,
        tod % 3600 / 60,
        tod % 60
    )
}

/// Now in ms since 1970 UTC.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn rfc3339_now() -> String {
    rfc3339(now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(rfc3339(1_000_000_000_123), "2001-09-09T01:46:40.123Z");
        // Leap day.
        assert_eq!(rfc3339(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
        assert_eq!(rfc3339(-1), "1969-12-31T23:59:59.999Z");
    }

    #[test]
    fn json_line() {
        let l = format_line(
            Format::Json,
            "T",
            Level::Warn,
            "a \"q\"\n",
            &[("k", "v\\"), ("n", "1")],
        );
        assert_eq!(
            l,
            r#"{"ts":"T","level":"warn","msg":"a \"q\"\n","k":"v\\","n":"1"}"#
        );
    }

    #[test]
    fn text_line() {
        let l = format_line(
            Format::Text,
            "T",
            Level::Info,
            "up",
            &[("a", "b c"), ("n", "1")],
        );
        assert_eq!(l, "T INFO  up a=\"b c\" n=1");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(json_string("\u{1}"), "\"\\u0001\"");
    }

    #[test]
    fn levels_order_and_parse() {
        assert!(Level::Debug > Level::Info && Level::Info > Level::Error);
        assert_eq!(Level::parse("warn"), Some(Level::Warn));
        assert_eq!(Level::parse("loud"), None);
    }
}
