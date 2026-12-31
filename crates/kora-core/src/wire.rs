//! The wire types: what a Tentacle sends to Kora, what Kora sends back, and
//! what the Proving Ground records. All are JSON (serde) and all carry a `v`
//! field with their schema version. A reader refuses a `v` it does not know
//! ([`Event::check`] and friends) instead of guessing.
//!
//! Times are unix milliseconds (`*_ms`). Maps are `BTreeMap`, so the JSON is
//! deterministic.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::hash;

/// Schema version of [`Event`].
pub const EVENT_V: u32 = 1;
/// Schema version of [`Heartbeat`].
pub const HEARTBEAT_V: u32 = 1;
/// Schema version of [`WouldHave`].
pub const WOULD_HAVE_V: u32 = 1;
/// Schema version of [`Order`].
pub const ORDER_V: u32 = 1;
/// Schema version of [`Incident`].
pub const INCIDENT_V: u32 = 1;

/// The domain tag in front of an order's canonical bytes, so a signature
/// over an order can never be replayed as a signature over anything else.
pub const ORDER_DOMAIN: &[u8] = b"kora-order/1\n";

/// Limits a receiver enforces on an event ([`Event::check`]).
pub const MAX_MESSAGE: usize = 16 * 1024;
/// Most fields on one event.
pub const MAX_FIELDS: usize = 64;

/// The field in which a Tentacle numbers what it says about a condition:
/// `<epoch>:<n>`, `n` only ever going up while the epoch stays (FT-1785).
pub const FIELD_ORDER: &str = "said_order";
/// Longest field key.
pub const MAX_FIELD_KEY: usize = 64;
/// Longest field value.
pub const MAX_FIELD_VALUE: usize = 1024;
/// Longest id-like string (device, unit, container, template, fingerprint).
pub const MAX_ID: usize = 256;

/// Where an event came from (design v2 section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The systemd journal (`journalctl -o json`).
    Journal,
    /// The kernel ring buffer (`/dev/kmsg`). Playbooks may also write `kernel`.
    #[serde(alias = "kernel")]
    Kmsg,
    /// udev device events.
    Udev,
    /// systemd unit state (D-Bus).
    Systemd,
    /// The Docker events API.
    Docker,
    /// `smartctl -j`.
    Smart,
    /// /proc, /sys, PSI, hwmon, and Kora's own detector findings.
    Metrics,
    /// Package manager simulations.
    Packages,
    /// Gateway, DNS and clock probes.
    Network,
    /// Local app APIs (Jellyfin, qBittorrent) and the Tentacle itself.
    App,
}

impl Source {
    /// Every source, in a fixed order.
    pub const ALL: [Source; 10] = [
        Source::Journal,
        Source::Kmsg,
        Source::Udev,
        Source::Systemd,
        Source::Docker,
        Source::Smart,
        Source::Metrics,
        Source::Packages,
        Source::Network,
        Source::App,
    ];

    /// The lowercase wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Journal => "journal",
            Source::Kmsg => "kmsg",
            Source::Udev => "udev",
            Source::Systemd => "systemd",
            Source::Docker => "docker",
            Source::Smart => "smart",
            Source::Metrics => "metrics",
            Source::Packages => "packages",
            Source::Network => "network",
            Source::App => "app",
        }
    }

    /// Parse a wire name (or `kernel` for [`Source::Kmsg`]).
    pub fn parse(s: &str) -> Option<Source> {
        if s == "kernel" {
            return Some(Source::Kmsg);
        }
        Source::ALL.into_iter().find(|x| x.as_str() == s)
    }
}

/// How bad an event is, on the syslog scale (emerg, alert and crit are
/// all [`Severity::Critical`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Debug chatter.
    Debug,
    /// Informational.
    Info,
    /// Normal but worth noting.
    Notice,
    /// Something may be wrong.
    Warning,
    /// Something is wrong.
    Error,
    /// Something is badly wrong (emerg, alert, crit).
    Critical,
}

impl Severity {
    /// From a syslog / journal `PRIORITY` (0 to 7). Out of range is `Debug`.
    pub fn from_syslog(priority: u8) -> Severity {
        match priority {
            0..=2 => Severity::Critical,
            3 => Severity::Error,
            4 => Severity::Warning,
            5 => Severity::Notice,
            6 => Severity::Info,
            _ => Severity::Debug,
        }
    }
}

/// How urgent a playbook's problem is for Flynn (the ticket priority scale).
/// `urgent` goes to the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Urgency {
    /// Record it.
    Low,
    /// Portal.
    Normal,
    /// Portal, prominently.
    High,
    /// Phone.
    Urgent,
}

/// A playbook's mode (design v2 section 4). Every playbook starts in `warn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Record only.
    Observe,
    /// Record "would have done X because Y", and do nothing.
    Warn,
    /// Do it (Flynn promotes a playbook to this, one at a time).
    Enforce,
    /// Ask Flynn for a Portal approval first.
    Ask,
}

/// One normalised, scrubbed event. Identical lines are deduplicated into
/// one event with a `count`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Schema version, [`EVENT_V`].
    pub v: u32,
    /// The FlynnOS device id, for example `DV-13`.
    pub device: String,
    /// Where it came from.
    pub source: Source,
    /// When it happened (the first occurrence when `count > 1`), unix ms.
    pub time_ms: i64,
    /// How bad.
    pub severity: Severity,
    /// The systemd unit, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// The container name, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// The Drain template id ([`crate::drain`]), when one was learned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The message, already scrubbed ([`crate::scrub`]).
    pub message: String,
    /// Structured fields (scrubbed too): `uuid`, `mount`, `label`, `pid`...
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// Stable identity of "the same thing again" ([`fingerprint`]).
    pub fingerprint: String,
    /// How many identical events this one stands for (at least 1).
    pub count: u64,
}

/// The fingerprint of an event: device, source, template (or the message
/// when no template is known) and unit or container.
pub fn fingerprint(
    device: &str,
    source: Source,
    template_or_message: &str,
    unit_or_container: &str,
) -> String {
    hash::id(
        "fp-",
        &[
            device,
            source.as_str(),
            template_or_message,
            unit_or_container,
        ],
    )
}

impl Event {
    /// A new event with count 1 and its fingerprint computed. `message`
    /// must already be scrubbed.
    pub fn new(
        device: impl Into<String>,
        source: Source,
        time_ms: i64,
        severity: Severity,
        message: impl Into<String>,
    ) -> Event {
        let mut e = Event {
            v: EVENT_V,
            device: device.into(),
            source,
            time_ms,
            severity,
            unit: None,
            container: None,
            template: None,
            message: message.into(),
            fields: BTreeMap::new(),
            fingerprint: String::new(),
            count: 1,
        };
        e.refresh_fingerprint();
        e
    }

    /// Set the unit (and refresh the fingerprint).
    pub fn with_unit(mut self, unit: impl Into<String>) -> Event {
        self.unit = Some(unit.into());
        self.refresh_fingerprint();
        self
    }

    /// Set the container (and refresh the fingerprint).
    pub fn with_container(mut self, container: impl Into<String>) -> Event {
        self.container = Some(container.into());
        self.refresh_fingerprint();
        self
    }

    /// Set the template id (and refresh the fingerprint).
    pub fn with_template(mut self, template: impl Into<String>) -> Event {
        self.template = Some(template.into());
        self.refresh_fingerprint();
        self
    }

    /// Add a field. Fields do not change the fingerprint.
    pub fn with_field(mut self, key: impl Into<String>, value: impl Into<String>) -> Event {
        let key = key.into();
        let scope = key == "unit_scope";
        self.fields.insert(key, value.into());
        if scope {
            self.refresh_fingerprint();
        }
        self
    }

    /// Recompute [`Event::fingerprint`] from the current values.
    pub fn refresh_fingerprint(&mut self) {
        let what = self.template.as_deref().unwrap_or(&self.message);
        let who = self
            .unit
            .as_deref()
            .or(self.container.as_deref())
            .unwrap_or("");
        // A unit of a user's own systemd manager is not the system unit of
        // the same name (FT-1369): its scope is part of who it is, so the
        // two never fold into one dedup window or one incident. System and
        // scope-less events keep the fingerprints they always had.
        let scoped;
        let who = match self.fields.get("unit_scope").map(String::as_str) {
            Some(s) if s != "system" && !s.is_empty() => {
                scoped = format!("{who}\u{1f}{s}");
                scoped.as_str()
            }
            _ => who,
        };
        self.fingerprint = fingerprint(&self.device, self.source, what, who);
    }

    /// A field by name. `unit`, `container`, `device`, `template`,
    /// `fingerprint` and `message` name the event's own values; anything
    /// else is looked up in [`Event::fields`].
    pub fn field(&self, name: &str) -> Option<&str> {
        match name {
            "unit" => self.unit.as_deref(),
            "container" => self.container.as_deref(),
            "device" => Some(&self.device),
            "template" => self.template.as_deref(),
            "fingerprint" => Some(&self.fingerprint),
            "message" => Some(&self.message),
            _ => self.fields.get(name).map(String::as_str),
        }
    }

    /// Check an event received from elsewhere: known version, sane sizes.
    pub fn check(&self) -> Result<(), Error> {
        let ctx = || format!("event {}", trunc(&self.fingerprint, 40));
        if self.v != EVENT_V {
            return Err(Error::new(
                ctx(),
                format!("unknown event version {}", self.v),
            ));
        }
        check_id(&self.device, "device").map_err(|m| Error::new(ctx(), m))?;
        for (name, val) in [
            ("unit", &self.unit),
            ("container", &self.container),
            ("template", &self.template),
        ] {
            if let Some(v) = val {
                check_id(v, name).map_err(|m| Error::new(ctx(), m))?;
            }
        }
        check_id(&self.fingerprint, "fingerprint").map_err(|m| Error::new(ctx(), m))?;
        if self.message.len() > MAX_MESSAGE {
            return Err(Error::new(ctx(), "message too long"));
        }
        if self.fields.len() > MAX_FIELDS {
            return Err(Error::new(ctx(), "too many fields"));
        }
        for (k, v) in &self.fields {
            if k.is_empty() || k.len() > MAX_FIELD_KEY {
                return Err(Error::new(ctx(), "bad field key length"));
            }
            if v.len() > MAX_FIELD_VALUE {
                return Err(Error::new(
                    ctx(),
                    format!("field {} too long", trunc(k, 40)),
                ));
            }
        }
        if self.count == 0 {
            return Err(Error::new(ctx(), "count must be at least 1"));
        }
        Ok(())
    }
}

fn check_id(s: &str, what: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > MAX_ID {
        return Err(format!("{what} is empty or too long"));
    }
    if s.chars().any(char::is_control) {
        return Err(format!("{what} has control characters"));
    }
    Ok(())
}

pub(crate) fn trunc(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// The state of one collector, as reported in a heartbeat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectorState {
    /// Running and producing.
    pub ok: bool,
    /// When it last produced an event, unix ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_ms: Option<i64>,
    /// A short, scrubbed error when it is not ok.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// "I am alive", sent on a fixed interval. Silence is the alarm
/// ([`crate::detect::heartbeat_overdue`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heartbeat {
    /// Schema version, [`HEARTBEAT_V`].
    pub v: u32,
    /// The FlynnOS device id.
    pub device: String,
    /// When it was sent, unix ms.
    pub time_ms: i64,
    /// Increases by one per heartbeat; a gap means heartbeats were lost.
    pub seq: u64,
    /// The Tentacle's version.
    pub tentacle_version: String,
    /// How often heartbeats are sent, so Kora knows when one is late.
    pub interval_ms: i64,
    /// Seconds since the device booted.
    pub uptime_s: u64,
    /// Events waiting in the offline spool.
    pub spool_depth: u64,
    /// Events the spool has dropped since it started (never critical ones).
    pub spool_dropped: u64,
    /// Spooled items Kora refused, waiting to be tried again.
    #[serde(default)]
    pub parked: u64,
    /// Shapes (kind and source) whose items are held back for that.
    #[serde(default)]
    pub held: u64,
    /// Each collector by name (`journal`, `kmsg`, `docker`...).
    #[serde(default)]
    pub collectors: BTreeMap<String, CollectorState>,
    /// The systemd units loaded on the device, so Kora's own plans keep a
    /// restart step for a unit that exists (FT-1367). Absent from an old
    /// Tentacle, and from a device without systemd: Kora then knows
    /// nothing about its units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<crate::reality::UnitReport>,
    /// What is active on the device, every few minutes (FT-1374). Absent
    /// from an old Tentacle, and between reports: Kora judges only what a
    /// report says. An old server ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<crate::expect::StateReport>,
}

impl Heartbeat {
    /// Check a received heartbeat: known version, sane sizes.
    pub fn check(&self) -> Result<(), Error> {
        let ctx = || "heartbeat".to_string();
        if self.v != HEARTBEAT_V {
            return Err(Error::new(
                ctx(),
                format!("unknown heartbeat version {}", self.v),
            ));
        }
        check_id(&self.device, "device").map_err(|m| Error::new(ctx(), m))?;
        check_id(&self.tentacle_version, "tentacle_version").map_err(|m| Error::new(ctx(), m))?;
        if self.interval_ms <= 0 {
            return Err(Error::new(ctx(), "interval must be positive"));
        }
        if self.collectors.len() > MAX_FIELDS {
            return Err(Error::new(ctx(), "too many collectors"));
        }
        if let Some(u) = &self.units {
            u.check().map_err(|m| Error::new(ctx(), m))?;
        }
        Ok(())
    }
}

/// One action: a verb from the fixed allowlist
/// ([`crate::playbook::ACTION_VERBS`]) and its arguments. Written in
/// playbooks as `verb:arg:arg`, for example `mount:/mnt/media`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Step {
    /// The verb.
    pub verb: String,
    /// The arguments, each passing [`safe_arg`].
    #[serde(default)]
    pub args: Vec<String>,
}

impl Step {
    /// A step from a verb and arguments.
    pub fn new(verb: impl Into<String>, args: &[&str]) -> Step {
        Step {
            verb: verb.into(),
            args: args.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.verb)?;
        for a in &self.args {
            write!(f, ":{a}")?;
        }
        Ok(())
    }
}

/// Longest action argument.
pub const MAX_ARG: usize = 256;

/// Is this a safe action argument? Only `A-Z a-z 0-9 . _ / @ + = , -`, at
/// most [`MAX_ARG`] bytes, not starting with `-` (no option injection), no
/// `..` (no path climbing). Spaces, quotes, `;`, `$`, backticks, `<` and
/// newlines are all refused, so an argument can never become a command.
pub fn safe_arg(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ARG
        && !s.starts_with('-')
        && !s.contains("..")
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'_' | b'/' | b'@' | b'+' | b'=' | b',' | b'-')
        })
}

/// The outcome of one read-only confirm check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    /// The check ran and passed.
    Passed,
    /// The check ran and failed.
    Failed,
    /// The check has not been run yet.
    NotRun,
}

/// One precondition of a plan and how it came out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Precondition {
    /// The rendered check, for example `mount_missing:/mnt/media`.
    pub check: String,
    /// How it came out.
    pub outcome: CheckOutcome,
}

/// The evidence that triggered a plan: the event, as it was received.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// The event's fingerprint.
    pub fingerprint: String,
    /// Its source.
    pub source: Source,
    /// Its template id, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Its scrubbed message.
    pub message: String,
    /// When it happened.
    pub time_ms: i64,
    /// How many times.
    pub count: u64,
    /// Its unit, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Its container, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
}

impl Evidence {
    /// The evidence for an event.
    pub fn of(e: &Event) -> Evidence {
        Evidence {
            fingerprint: e.fingerprint.clone(),
            source: e.source,
            template: e.template.clone(),
            message: e.message.clone(),
            time_ms: e.time_ms,
            count: e.count,
            unit: e.unit.clone(),
            container: e.container.clone(),
        }
    }
}

/// A plan: what Kora would have done, and why (design v2 section 5). The
/// planner produces these and never runs them. In `warn` mode this is the
/// whole output; in `enforce` it becomes an [`Order`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WouldHave {
    /// Schema version, [`WOULD_HAVE_V`].
    pub v: u32,
    /// Stable id of this plan.
    pub id: String,
    /// The device it is about.
    pub device: String,
    /// The playbook that made it.
    pub playbook: String,
    /// The playbook's mode when it was made.
    pub mode: Mode,
    /// When it was made, unix ms.
    pub at_ms: i64,
    /// The grouping key (cooldowns and tries count per key).
    pub key: String,
    /// How urgent.
    pub urgency: Urgency,
    /// The playbook's explanation, filled in (data, not instructions).
    pub explain: String,
    /// The event that triggered it.
    pub trigger: Evidence,
    /// The confirm checks and how they came out.
    pub preconditions: Vec<Precondition>,
    /// The exact actions, in order. Every verb is in the playbook's fixed lists.
    pub actions: Vec<Step>,
    /// What should be true afterwards.
    pub expected: String,
    /// Which attempt this is for the key (1 is the first).
    pub attempt: u32,
    /// True when the tries ran out and these actions are the escalation.
    pub escalated: bool,
    /// Reasons the plan cannot go ahead even if every check passes (for
    /// example a field value that is not a safe argument).
    #[serde(default)]
    pub blocked: Vec<String>,
    /// Notes for the reader (steps skipped because a service was off on purpose).
    #[serde(default)]
    pub notes: Vec<String>,
}

impl WouldHave {
    /// Would it act? All preconditions passed and nothing blocked it.
    pub fn ready(&self) -> bool {
        self.blocked.is_empty()
            && self
                .preconditions
                .iter()
                .all(|p| p.outcome == CheckOutcome::Passed)
    }
}

/// A signed action order from Kora to a device's `tentacle-act`. The
/// signature is opaque bytes here (the service crates choose the
/// algorithm); [`Order::signed_payload`] is exactly what is signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    /// Schema version, [`ORDER_V`].
    pub v: u32,
    /// Unique order id.
    pub id: String,
    /// The device that must run it.
    pub device: String,
    /// When Kora issued it, unix ms.
    pub issued_ms: i64,
    /// After this the device refuses it, unix ms.
    pub expires_ms: i64,
    /// The playbook it comes from.
    pub playbook: String,
    /// The plan it comes from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub would_have: Option<String>,
    /// The mode (only `enforce` or an approved `ask` is ever run).
    pub mode: Mode,
    /// The actions, in order.
    pub actions: Vec<Step>,
    /// A one-time value so a replayed order is caught.
    pub nonce: String,
    /// The signature over [`Order::signed_payload`]. Hex on the wire.
    #[serde(with = "hex_bytes", default)]
    pub signature: Vec<u8>,
}

/// The signed part of an order: every field except the signature, in a
/// fixed order.
#[derive(Serialize)]
struct OrderBody<'a> {
    v: u32,
    id: &'a str,
    device: &'a str,
    issued_ms: i64,
    expires_ms: i64,
    playbook: &'a str,
    would_have: Option<&'a str>,
    mode: Mode,
    actions: &'a [Step],
    nonce: &'a str,
}

impl Order {
    /// The canonical bytes a signature covers: [`ORDER_DOMAIN`] followed by
    /// the compact JSON of every field except the signature, in declaration
    /// order. Deterministic: the same order always gives the same bytes.
    ///
    /// Errors only if the body cannot be serialised (it never should); a
    /// signer or verifier must treat an error as "do not sign / reject",
    /// never as an empty payload.
    pub fn signed_payload(&self) -> Result<Vec<u8>, Error> {
        let body = OrderBody {
            v: self.v,
            id: &self.id,
            device: &self.device,
            issued_ms: self.issued_ms,
            expires_ms: self.expires_ms,
            playbook: &self.playbook,
            would_have: self.would_have.as_deref(),
            mode: self.mode,
            actions: &self.actions,
            nonce: &self.nonce,
        };
        let json = serde_json::to_vec(&body).map_err(|e| {
            Error::new(
                format!("order {}", trunc(&self.id, 40)),
                format!("cannot serialise the signed payload: {e}"),
            )
        })?;
        let mut out = ORDER_DOMAIN.to_vec();
        out.extend(json);
        Ok(out)
    }

    /// The device-side shape check, before the signature check: known
    /// version, meant for `device`, not expired at `now_ms`, a runnable
    /// mode, and every action on the allowlist with safe arguments. The
    /// signature itself is checked by the service crate.
    pub fn check(&self, device: &str, now_ms: i64) -> Result<(), Error> {
        let ctx = || format!("order {}", trunc(&self.id, 40));
        if self.v != ORDER_V {
            return Err(Error::new(
                ctx(),
                format!("unknown order version {}", self.v),
            ));
        }
        if self.device != device {
            return Err(Error::new(ctx(), "order is for another device"));
        }
        if now_ms > self.expires_ms {
            return Err(Error::new(ctx(), "order has expired"));
        }
        if self.issued_ms > self.expires_ms {
            return Err(Error::new(ctx(), "order expires before it was issued"));
        }
        if !matches!(self.mode, Mode::Enforce | Mode::Ask) {
            return Err(Error::new(ctx(), "only enforce or approved ask orders run"));
        }
        if self.nonce.is_empty() || self.nonce.len() > MAX_ID {
            return Err(Error::new(ctx(), "bad nonce"));
        }
        if self.actions.is_empty() {
            return Err(Error::new(ctx(), "no actions"));
        }
        for step in &self.actions {
            if !crate::playbook::ACTION_VERBS.contains(&step.verb.as_str()) {
                return Err(Error::new(
                    ctx(),
                    format!("verb {} is not on the allowlist", trunc(&step.verb, 40)),
                ));
            }
            if let Some(bad) = step.args.iter().find(|a| !safe_arg(a)) {
                return Err(Error::new(
                    ctx(),
                    format!("unsafe argument {:?}", trunc(bad, 40)),
                ));
            }
        }
        Ok(())
    }
}

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], ser: S) -> Result<S::Ok, S::Error> {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            s.push_str(&format!("{b:02x}"));
        }
        ser.serialize_str(&s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(de)?;
        if s.len() % 2 != 0 || s.len() > 8192 {
            return Err(serde::de::Error::custom("bad signature hex length"));
        }
        // Only ASCII hex digit pairs: `u8::from_str_radix` alone would also
        // take a sign such as "+f".
        if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(serde::de::Error::custom("bad signature hex"));
        }
        s.as_bytes()
            .chunks(2)
            .map(|pair| {
                std::str::from_utf8(pair)
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or_else(|| serde::de::Error::custom("bad signature hex"))
            })
            .collect()
    }
}

/// One event's part in an incident.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentEvent {
    /// The event's fingerprint.
    pub fingerprint: String,
    /// The dependency-map node it belongs to, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// First seen, unix ms.
    pub first_ms: i64,
    /// Last seen, unix ms.
    pub last_ms: i64,
    /// How many times.
    pub count: u64,
    /// Its scrubbed message (the first one).
    pub message: String,
    /// The systemd unit it is about, if any. Absent from a record written
    /// before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// The cause of an incident: the most upstream thing that went wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cause {
    /// The fingerprint of the causing event.
    pub fingerprint: String,
    /// Its node in the dependency map, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Its scrubbed message.
    pub message: String,
    /// When nothing upstream was seen yet but the affected nodes share an
    /// upstream node, that node is the suspect (for example the drive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspect: Option<String>,
}

/// One problem, one incident: related events on a device within a window,
/// with one cause (design v2 section 1, "Tie events together").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incident {
    /// Schema version, [`INCIDENT_V`].
    pub v: u32,
    /// Stable id.
    pub id: String,
    /// The device.
    pub device: String,
    /// When it opened, unix ms.
    pub opened_ms: i64,
    /// The last event in it, unix ms.
    pub last_ms: i64,
    /// The cause.
    pub cause: Cause,
    /// The worst severity seen.
    pub severity: Severity,
    /// Total event count.
    pub count: u64,
    /// The events, one entry per fingerprint, oldest first.
    pub events: Vec<IncidentEvent>,
    /// True once the window passed with no new event.
    pub closed: bool,
}
