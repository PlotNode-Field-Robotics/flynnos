//! Structured logs: one line per event on stderr, as JSON (default) or plain
//! text. stderr is where launchd (to the log file) and systemd (to the
//! journal) collect them. The timestamp and the JSON escaping are written out
//! here.
//!
//! Time zones (F-013): JSON lines keep the UTC instant in `ts` and add an
//! `offset` field (the home zone's offset at that instant, like `-07:00`), so
//! machines get an exact instant and a person can read the local time. Text
//! lines are for people and show the local time with its offset.

use flynnos_platform::HomeZone;
use std::fmt;
use std::io::Write;
use std::sync::{Arc, OnceLock};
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

static LOGGER: OnceLock<(Level, Format, HomeZone)> = OnceLock::new();
static TOWER: OnceLock<Arc<iotower::LogBus>> = OnceLock::new();

/// Also send every event to I/O TOWER, as source `flynnos`. The first call
/// wins. The bus applies its own floor, so events the stderr level hides
/// can still be there (and the other way round).
pub fn attach(bus: Arc<iotower::LogBus>) {
    let _ = TOWER.set(bus);
}

fn tower_level(l: Level) -> iotower::Level {
    match l {
        Level::Error => iotower::Level::Error,
        Level::Warn => iotower::Level::Warn,
        Level::Info => iotower::Level::Info,
        Level::Debug => iotower::Level::Debug,
    }
}

/// Set the level, format and home zone for the process. The first call wins.
pub fn init(level: Level, format: Format, zone: HomeZone) {
    let _ = LOGGER.set((level, format, zone));
}

fn settings() -> (Level, Format, HomeZone) {
    LOGGER
        .get()
        .cloned()
        .unwrap_or((Level::Info, Format::Text, HomeZone::default()))
}

/// Write one event. `fields` are extra key/value pairs.
pub fn log(level: Level, msg: &str, fields: &[(&str, &str)]) {
    if let Some(bus) = TOWER.get() {
        bus.log("flynnos", tower_level(level), msg, fields);
    }
    if level <= settings().0 {
        to_stderr(level, msg, fields);
    }
}

/// Places of the in-memory feed that the remote door's request noise may
/// hold (FT-1713).
const NOISE_PLACES: usize = 1000;

/// The service's I/O TOWER bus. Anyone on the internet can write to the
/// remote door's noise source, from as many addresses as they have, so it
/// gets a share of the ring of its own: a flood never scrolls out a wrong
/// PIN or a revoked grant.
pub fn service_bus(clock: Arc<dyn iotower::Clock>) -> iotower::LogBus {
    let noise = flynnos_mcp::remote::NOISE_SOURCE.to_string();
    let cfg = iotower::Config {
        source_caps: [(noise, NOISE_PLACES)].into(),
        ..Default::default()
    };
    iotower::LogBus::new(cfg, clock).with_persist(Arc::new(AuthRecord))
}

/// Keeps the remote door's security record past a restart (FT-1511): the
/// warnings and errors of source `flynnos.auth` are also written to stderr,
/// which the journal (or launchd's log file) keeps. The configured log level
/// does not hide them. Other sources, the door's request noise included, are
/// not copied.
pub struct AuthRecord;

impl iotower::Persist for AuthRecord {
    fn persist(&self, e: &iotower::Entry) {
        if let Some((level, fields)) = auth_record(e) {
            to_stderr(level, &e.message, &fields);
        }
    }
}

/// The level and fields [`AuthRecord`] writes for `e`; `None` when it is not
/// part of the record. Pure.
fn auth_record(e: &iotower::Entry) -> Option<(Level, Vec<(&str, &str)>)> {
    if e.source.as_str() != flynnos_mcp::remote::AUDIT_SOURCE {
        return None;
    }
    let level = match e.level {
        iotower::Level::Error => Level::Error,
        iotower::Level::Warn => Level::Warn,
        _ => return None,
    };
    let mut fields = vec![("log", e.source.as_str())];
    fields.extend(e.fields.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    Some((level, fields))
}

/// Write one event to stderr only, whatever the configured level.
fn to_stderr(level: Level, msg: &str, fields: &[(&str, &str)]) {
    let (_, format, zone) = settings();
    let ms = now_ms();
    let line = format_line(
        format,
        &Stamp {
            utc: rfc3339(ms),
            local: zone.format(ms),
            offset: zone.offset_string(ms),
        },
        level,
        msg,
        fields,
    );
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

/// One instant, written three ways.
pub struct Stamp {
    /// `2026-07-01T12:00:00.000Z`
    pub utc: String,
    /// `2026-07-01T05:00:00.000-07:00`
    pub local: String,
    /// `-07:00`
    pub offset: String,
}

/// Render one event as a line (no newline). Pure.
pub fn format_line(
    format: Format,
    at: &Stamp,
    level: Level,
    msg: &str,
    fields: &[(&str, &str)],
) -> String {
    match format {
        Format::Json => {
            let mut s = format!(
                "{{\"ts\":\"{}\",\"offset\":\"{}\",\"level\":\"{level}\",\"msg\":{}",
                at.utc,
                at.offset,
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
            let mut s = format!("{} {:<5} {msg}", at.local, level.as_str().to_uppercase());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp() -> Stamp {
        Stamp {
            utc: "U".into(),
            local: "L".into(),
            offset: "-07:00".into(),
        }
    }

    #[test]
    fn json_keeps_utc_and_adds_the_offset_text_shows_local() {
        let zone = HomeZone::default();
        let ms = 1_784_116_800_000; // 2026-07-15T12:00:00Z
        let at = Stamp {
            utc: rfc3339(ms),
            local: zone.format(ms),
            offset: zone.offset_string(ms),
        };
        assert_eq!(
            format_line(Format::Json, &at, Level::Info, "up", &[]),
            r#"{"ts":"2026-07-15T12:00:00.000Z","offset":"-07:00","level":"info","msg":"up"}"#
        );
        assert_eq!(
            format_line(Format::Text, &at, Level::Info, "up", &[]),
            "2026-07-15T05:00:00.000-07:00 INFO  up"
        );
    }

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
            &stamp(),
            Level::Warn,
            "a \"q\"\n",
            &[("k", "v\\"), ("n", "1")],
        );
        assert_eq!(
            l,
            r#"{"ts":"U","offset":"-07:00","level":"warn","msg":"a \"q\"\n","k":"v\\","n":"1"}"#
        );
    }

    #[test]
    fn text_line() {
        let l = format_line(
            Format::Text,
            &stamp(),
            Level::Info,
            "up",
            &[("a", "b c"), ("n", "1")],
        );
        assert_eq!(l, "L INFO  up a=\"b c\" n=1");
    }

    #[test]
    fn the_auth_record_is_kept_and_request_noise_is_not() {
        use flynnos_mcp::remote::{AUDIT_SOURCE, NOISE_SOURCE};
        let bus = iotower::LogBus::system();
        let fields = [("grant", "g-1"), ("source", "198.51.100.7")];
        bus.log(
            AUDIT_SOURCE,
            iotower::Level::Error,
            "grant.approved",
            &fields,
        );
        bus.log(
            AUDIT_SOURCE,
            iotower::Level::Info,
            "token.refreshed",
            &fields,
        );
        bus.log(
            NOISE_SOURCE,
            iotower::Level::Warn,
            "authorize.rejected",
            &fields,
        );
        bus.log("flynnos", iotower::Level::Error, "other", &fields);
        let t = bus.tail(&iotower::Filter::default(), None, 10);
        assert_eq!(t.entries.len(), 4);
        let kept: Vec<String> = t
            .entries
            .iter()
            .filter_map(|e| {
                let (level, f) = auth_record(e)?;
                Some(format_line(Format::Json, &stamp(), level, &e.message, &f))
            })
            .collect();
        assert_eq!(
            kept,
            [
                r#"{"ts":"U","offset":"-07:00","level":"error","msg":"grant.approved","log":"flynnos.auth","grant":"g-1","source":"198.51.100.7"}"#
            ]
        );
    }

    #[test]
    fn a_noise_flood_from_many_addresses_leaves_a_wrong_pin_in_the_feed() {
        use flynnos_mcp::remote::{AUDIT_SOURCE, NOISE_SOURCE};
        let clock = Arc::new(iotower::ManualClock::new(0));
        let bus = service_bus(clock.clone());
        bus.log(AUDIT_SOURCE, iotower::Level::Warn, "pin.wrong", &[]);
        bus.log(AUDIT_SOURCE, iotower::Level::Warn, "grant.revoked", &[]);
        // more lines than the whole ring holds, slow enough that the
        // source's rate limit lets every one in
        for i in 0..6000 {
            clock.advance(100);
            let source = format!("192.0.2.{}", i % 250);
            bus.log(
                NOISE_SOURCE,
                iotower::Level::Warn,
                "authorize.rejected",
                &[("source", &source)],
            );
        }
        // only the noise lines say "rejected"; the oldest two are the record
        let t = bus.tail(&iotower::Filter::default(), Some(0), 2);
        let first: Vec<&str> = t.entries.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(first, ["pin.wrong", "grant.revoked"]);
        assert_eq!(
            bus.count(&iotower::Filter::default(), None),
            NOISE_PLACES + 2
        );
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
