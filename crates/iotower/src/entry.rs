//! The types: levels, sources, what a source sends and what the feed keeps.

use std::collections::BTreeMap;
use std::fmt;

/// How loud a line is. Ordered by severity: `Trace < ... < Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// Every level, quietest first.
    pub const ALL: [Level; 5] = [
        Level::Trace,
        Level::Debug,
        Level::Info,
        Level::Warn,
        Level::Error,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.as_str() == s)
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A hierarchical source name: dot-separated segments of `a-z 0-9 _ -`, like
/// `arcade.power`, `usb`, `mcp`, `tron`, `systemd.ssh` or `plugin.tickets`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Source(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceError(pub String);

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SourceError {}

fn seg_ok(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

impl Source {
    pub const MAX_LEN: usize = 64;
    pub const MAX_DEPTH: usize = 6;

    /// A source name, checked.
    pub fn new(s: &str) -> Result<Source, SourceError> {
        if s.len() > Self::MAX_LEN {
            return Err(SourceError(format!(
                "a source name is at most {} bytes",
                Self::MAX_LEN
            )));
        }
        let segs: Vec<&str> = s.split('.').collect();
        if segs.len() > Self::MAX_DEPTH {
            return Err(SourceError(format!(
                "a source name has at most {} segments",
                Self::MAX_DEPTH
            )));
        }
        if !segs.iter().all(|g| seg_ok(g)) {
            return Err(SourceError(format!(
                "{s:?} is not a source name; use dot-separated segments of a-z, 0-9, _ and -"
            )));
        }
        Ok(Source(s.to_owned()))
    }

    /// A source name made from any text (a unit name, a plugin id): letters
    /// are lowercased, other characters become `-`, empty segments are
    /// dropped. Never fails; an empty result is `unknown`.
    pub fn sanitize(s: &str) -> Source {
        let mut segs: Vec<String> = s
            .split('.')
            .map(|g| {
                g.chars()
                    .map(|c| {
                        let c = c.to_ascii_lowercase();
                        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect::<String>()
            })
            .filter(|g| !g.is_empty())
            .collect();
        segs.truncate(Self::MAX_DEPTH);
        let mut out = segs.join(".");
        if out.len() > Self::MAX_LEN {
            out.truncate(Self::MAX_LEN);
            while out.ends_with('.') {
                out.pop();
            }
        }
        if out.is_empty() {
            out = "unknown".into();
        }
        Source(out)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The first segment (`arcade` for `arcade.power`): the lens tab.
    pub fn top(&self) -> &str {
        self.0.split('.').next().unwrap_or(&self.0)
    }

    /// Is this source `prefix` or below it? `arcade` covers `arcade.power`
    /// but not `arcadia`.
    pub fn under(&self, prefix: &str) -> bool {
        prefix.is_empty()
            || self.0 == prefix
            || (self.0.starts_with(prefix) && self.0.as_bytes().get(prefix.len()) == Some(&b'.'))
    }

    /// `self.seg`, with `seg` sanitized.
    pub fn child(&self, seg: &str) -> Source {
        Source::sanitize(&format!("{}.{}", self.0, seg.replace('.', "-")))
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One line as a source sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// When it happened by the source's own clock (ms since 1970 UTC);
    /// `None` means "now" by the bus clock.
    pub ts_ms: Option<i64>,
    pub source: Source,
    pub level: Level,
    pub message: String,
    pub fields: BTreeMap<String, String>,
}

impl Record {
    pub fn new(source: Source, level: Level, message: impl Into<String>) -> Record {
        Record {
            ts_ms: None,
            source,
            level,
            message: message.into(),
            fields: BTreeMap::new(),
        }
    }

    pub fn at(mut self, ts_ms: i64) -> Record {
        self.ts_ms = Some(ts_ms);
        self
    }

    pub fn field(mut self, k: impl Into<String>, v: impl Into<String>) -> Record {
        self.fields.insert(k.into(), v.into());
        self
    }
}

/// What an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A line from a source (possibly repeated, see [`Entry::count`]).
    Line,
    /// The visible marker for lines a source's rate limit dropped.
    Dropped { lines: u64 },
}

/// One entry of the feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Arrival order across all sources; never reused.
    pub seq: u64,
    /// The feed cursor at this entry's last change (made, repeated, acked).
    pub touched: u64,
    /// When it happened (the source's time, else the bus time on arrival).
    pub ts_ms: i64,
    /// Bus time of the first and the latest occurrence.
    pub first_ms: i64,
    pub last_ms: i64,
    pub source: Source,
    pub level: Level,
    pub message: String,
    pub fields: BTreeMap<String, String>,
    /// How many identical lines this entry stands for (the xN).
    pub count: u64,
    pub kind: Kind,
    /// Shown above the feed until acked. Errors are pinned on arrival.
    pub pinned: bool,
    pub acked: bool,
}

impl Entry {
    /// Pinned and not yet acked.
    pub fn unacked(&self) -> bool {
        self.pinned && !self.acked
    }
}
