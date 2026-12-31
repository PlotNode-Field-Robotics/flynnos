//! `[kora]` in `flynnosd.toml`: Kora on ARCADE.
//!
//! ```toml
//! [kora]
//! enabled = true
//! listen = "127.0.0.1:7841"        # loopback; Caddy proxies /kora/v1/ingest to it
//! retention_days = 30              # raw events; would-haves 90 days; incidents kept
//! raw_mb_per_day = 256             # raw event bytes stored per day
//! tickets_per_hour = 10            # new tickets per hour, then one rollup
//! heartbeat_misses = 3
//! sleepy_devices = ["DV-7"]        # laptops: "last seen", a ticket after 7 days, never the phone
//! off_on_purpose = ["DV-5"]        # switched off on purpose: no silence, no alert, no ticket
//! accepted_settings = { DV-9 = ["firewall", "filevault"] }  # off and accepted: not a problem
//! alert_cooldown_min = 120
//! phone = false                    # notices to the phone (FT-2014)
//! phone_service = "notify.mobile_app_my_phone"
//! portal_url = "https://portal.example"
//! lab_repo = "owner/kora-proving-ground"
//! lab_token_file = "/etc/flynnos/secrets/kora-lab-token"
//! explain = false                  # plain-words explain line from Cloudflare Workers AI (FT-1144)
//! explain_token_file = "/etc/flynnos/secrets/cloudflare-workers-ai"
//! ```
//!
//! Only a token file's path is ever written here (RL-51): the token is read
//! when the lab pull runs, never logged and never kept.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;

/// Every key, with the words the GEM settings page shows (`flynnosd` lists
/// them in its own `KEYS` too; a test checks they match).
pub const KEYS: &[(&str, &str)] = &[
    (
        "kora.enabled",
        "true or false, default false; run Kora: the Tentacle ingest listener, incidents, the warn-mode planner, silence alerts and the scorecard",
    ),
    (
        "kora.listen",
        "loopback address and port, default 127.0.0.1:7841; where the ingest listener takes signed Tentacle batches (Caddy proxies /kora/v1/ingest here over HTTPS)",
    ),
    (
        "kora.retention_days",
        "integer 1 to 365, default 30; days raw events and heartbeats are kept (would-haves are kept 90 days; incidents and scores for good)",
    ),
    (
        "kora.raw_mb_per_day",
        "integer 1 to 65536, default 256; MiB of raw events and heartbeats stored per UTC day (past it events are dropped, counted, and Kora opens one incident about it that day)",
    ),
    (
        "kora.heartbeat_misses",
        "integer 1 to 20, default 3; heartbeats a Tentacle may miss before Kora opens a silence incident and alerts",
    ),
    (
        "kora.sleepy_devices",
        "list of device ids, default empty; devices that sleep or leave home, such as laptops: their silence shows as asleep with when they were last seen, opens a ticket only after 7 days and never alerts the phone",
    ),
    (
        "kora.off_on_purpose",
        "list of device ids, default empty; devices switched off on purpose: while one is off Kora opens no silence incident, alert or ticket for it and its health row says it is listed as off on purpose; while it is on its events count, its silence does not (a watcher saying only that it is unreachable is kept raw and makes no incident)",
    ),
    (
        "kora.accepted_settings",
        "table of device id to list of security settings (sip, filevault, firewall, gatekeeper), default empty; a setting that is off and accepted on that device makes no incident, plan or ticket (its events stay stored, the health view lists it); any other setting that goes off still counts",
    ),
    (
        "kora.batches_per_min",
        "integer 1 to 600, default 30; signed batches one device may send per minute (more are answered 429)",
    ),
    (
        "kora.events_per_min",
        "integer 10 to 100000, default 5000; events one device may send per minute (more are answered 429)",
    ),
    (
        "kora.incident_window_min",
        "integer 1 to 1440, default 30; minutes a quiet incident stays open for related events to join it",
    ),
    (
        "kora.cross_min_devices",
        "integer 2 to 64, default 2; devices with the same problem at once that make one cross-device incident",
    ),
    (
        "kora.phone",
        "true or false, default false; send Kora's short list of problems to the phone as Home Assistant companion app notices (needs phone_service)",
    ),
    (
        "kora.phone_service",
        "a notify.mobile_app_... service, required with phone; the Home Assistant companion app service of the phone that gets Kora's notices",
    ),
    (
        "kora.portal_url",
        "https address, optional; the Portal's address, so a phone notice opens the incident's page",
    ),
    (
        "kora.alerts",
        "true or false, default true; urgent incidents and silences go to the phone through the Home Assistant alert event; not raised while phone is on",
    ),
    (
        "kora.alert_cooldown_min",
        "integer 1 to 10080, default 120; minutes before the same incident fingerprint may alert the phone again",
    ),
    (
        "kora.tickets",
        "true or false, default true; one bug ticket (tag kora) per incident fingerprint, its count updated instead of duplicates",
    ),
    (
        "kora.tickets_per_hour",
        "integer 1 to 1000, default 10; most new tickets Kora makes in one hour across all devices (past it one rollup ticket counts the rest)",
    ),
    (
        "kora.maps_dir",
        "absolute path, optional; a folder of dependency maps, one <device id>.toml per device (for example DV-13.toml)",
    ),
    (
        "kora.lab_repo",
        "owner/name, optional; the public Proving Ground repository whose bundle-* artifacts the lab pull scores (empty: no lab pull)",
    ),
    (
        "kora.lab_token_file",
        "absolute path, required with lab_repo; a file holding only a read-only GitHub token (artifact downloads need one), not readable by group or others",
    ),
    (
        "kora.lab_every_min",
        "integer 30 to 10080, default 360; minutes between Proving Ground pulls",
    ),
    (
        "kora.lab_max_bundles",
        "integer 1 to 200, default 20; most new bundles scored in one pull",
    ),
    (
        "kora.explain",
        "true or false, default false; add an AI-written plain-words explain line to incidents, written by Cloudflare Workers AI from pseudonymised, scrubbed log text (needs explain_token_file; warn only, never changes anything)",
    ),
    (
        "kora.explain_token_file",
        "absolute path, required with explain; a file holding only a Cloudflare API token for Workers AI, not readable by group or others",
    ),
    (
        "kora.explain_users",
        "list of names, default empty; the household's user names, which are always masked before any text is sent to Workers AI (every device name in FlynnOS is masked too)",
    ),
    (
        "kora.explain_model",
        "Workers AI model name such as @cf/google/gemma-4-26b-a4b-it, default @cf/google/gemma-4-26b-a4b-it; the hosted model that writes the explain line",
    ),
    (
        "kora.explain_allow_addresses",
        "list of IPs or CIDRs, default empty, at most 64; with explain on, the service unit may reach these addresses (IPAddressAllow) so it can call Workers AI; Cloudflare's published ranges and the resolver are the usual value; the unit changes at the next flynnosd install",
    ),
    (
        "kora.explain_calls_per_day",
        "integer 1 to 10000, default 50; most Workers AI calls Kora makes per UTC day (an incident is explained once, so this is also the most new incidents explained per day)",
    ),
    (
        "kora.explain_timeout_s",
        "integer 2 to 120, default 60; seconds one Workers AI call may take before it is given up (the incident is left as it is)",
    ),
];

/// Days a sleepy device may stay silent before Kora opens an incident (a
/// ticket, never a phone alert).
pub const SLEEPY_TICKET_DAYS: i64 = 7;

/// The most devices `sleepy_devices` takes (also `off_on_purpose` and
/// `accepted_settings`).
pub const MAX_SLEEPY: usize = 64;

/// The security settings a Tentacle reports as off (the Mac agent's four):
/// what `accepted_settings` may name.
pub const POSTURE_SETTINGS: &[&str] = &["sip", "filevault", "firewall", "gatekeeper"];

/// A config value Kora refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// A key Kora does not read.
    Unknown(String),
    /// A key with a value it does not take.
    Invalid { key: String, want: String },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Unknown(k) => write!(f, "unknown key {k}"),
            ConfigError::Invalid { key, want } => write!(f, "{key}: want {want}"),
        }
    }
}

/// The `[kora]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KoraConfig {
    pub enabled: bool,
    pub listen: SocketAddr,
    pub retention_days: u32,
    pub heartbeat_misses: u32,
    /// Devices whose silence is normal (laptops): see [`SLEEPY_TICKET_DAYS`].
    pub sleepy_devices: Vec<String>,
    /// Devices that are off on purpose: their silence is not a problem.
    pub off_on_purpose: Vec<String>,
    /// Device to the security settings that may be off on it.
    pub accepted_settings: BTreeMap<String, BTreeSet<String>>,
    pub batches_per_min: u32,
    pub events_per_min: u32,
    pub incident_window_min: u32,
    pub cross_min_devices: u32,
    pub alerts: bool,
    /// Send notices to the phone ([`crate::phone`]).
    pub phone: bool,
    pub phone_service: Option<String>,
    pub portal_url: Option<String>,
    pub alert_cooldown_min: u32,
    pub tickets: bool,
    pub tickets_per_hour: u32,
    pub raw_mb_per_day: u32,
    pub maps_dir: Option<PathBuf>,
    pub lab_repo: Option<String>,
    pub lab_token_file: Option<PathBuf>,
    pub lab_every_min: u32,
    pub lab_max_bundles: u32,
    /// The hosted explain line (FT-1144). Off by default.
    pub explain: bool,
    pub explain_token_file: Option<PathBuf>,
    /// User names that are always masked in text sent out.
    pub explain_users: Vec<String>,
    pub explain_model: String,
    /// IPs or CIDRs added to the service unit's `IPAddressAllow=` when
    /// `explain` is on, so the sandbox lets the Workers AI call out.
    pub explain_allow_addresses: Vec<String>,
    pub explain_calls_per_day: u32,
    pub explain_timeout_s: u32,
}

/// The default Workers AI model: the nearest hosted match to the lab
/// scoreboard's winner, a small Qwen.
pub const DEFAULT_EXPLAIN_MODEL: &str = "@cf/google/gemma-4-26b-a4b-it";

/// Is `s` a Workers AI model name: `@cf/<vendor>/<model>`, plain characters
/// only, nothing that could change a request path?
pub fn valid_model(s: &str) -> bool {
    let parts: Vec<&str> = s.split('/').collect();
    s.len() <= 100
        && matches!(parts.as_slice(), ["@cf", v, m]
            if [v, m].iter().all(|p| !p.is_empty()
                && !p.starts_with('.')
                && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'))))
}

/// The most addresses `explain_allow_addresses` takes.
pub const MAX_ALLOW: usize = 64;

/// Is `s` an IP address or an `address/prefix` CIDR, exactly as written
/// (no spaces, prefix in range)? Fit for `IPAddressAllow=`.
pub fn valid_cidr(s: &str) -> bool {
    use std::net::IpAddr;
    let (addr, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    let Ok(ip) = addr.parse::<IpAddr>() else {
        return false;
    };
    if ip.is_unspecified() {
        return false;
    }
    match prefix {
        None => true,
        Some(p) => {
            // no wide prefixes: shorter than /8 (v4) or /16 (v6) would open
            // most of the internet, so `0.0.0.0/0` and `::/0` are refused
            let (min, max) = if ip.is_ipv4() { (8, 32) } else { (16, 128) };
            !p.is_empty()
                && p.len() <= 3
                && p.bytes().all(|b| b.is_ascii_digit())
                && !(p.len() > 1 && p.starts_with('0'))
                && p.parse::<u32>().is_ok_and(|n| (min..=max).contains(&n))
        }
    }
}

/// The default listen address: loopback, so only Caddy (on the same box)
/// reaches it.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7841";

impl Default for KoraConfig {
    fn default() -> Self {
        KoraConfig {
            enabled: false,
            listen: DEFAULT_LISTEN.parse().expect("a valid address"),
            retention_days: 30,
            heartbeat_misses: 3,
            sleepy_devices: Vec::new(),
            off_on_purpose: Vec::new(),
            accepted_settings: BTreeMap::new(),
            batches_per_min: 30,
            events_per_min: 5000,
            incident_window_min: 30,
            cross_min_devices: 2,
            alerts: true,
            phone: false,
            phone_service: None,
            portal_url: None,
            alert_cooldown_min: 120,
            tickets: true,
            tickets_per_hour: 10,
            raw_mb_per_day: 256,
            maps_dir: None,
            lab_repo: None,
            lab_token_file: None,
            lab_every_min: 360,
            lab_max_bundles: 20,
            explain: false,
            explain_token_file: None,
            explain_users: Vec::new(),
            explain_model: DEFAULT_EXPLAIN_MODEL.to_string(),
            explain_allow_addresses: Vec::new(),
            explain_calls_per_day: 50,
            explain_timeout_s: 60,
        }
    }
}

fn invalid(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: format!("kora.{key}"),
        want: want.into(),
    }
}

fn boolean(t: &mut toml::Table, key: &str, into: &mut bool) -> Result<(), ConfigError> {
    match t.remove(key) {
        None => Ok(()),
        Some(toml::Value::Boolean(b)) => {
            *into = b;
            Ok(())
        }
        Some(_) => Err(invalid(key, "true or false")),
    }
}

fn int(
    t: &mut toml::Table,
    key: &str,
    lo: u32,
    hi: u32,
    into: &mut u32,
) -> Result<(), ConfigError> {
    match t.remove(key) {
        None => Ok(()),
        Some(toml::Value::Integer(n)) if (i64::from(lo)..=i64::from(hi)).contains(&n) => {
            *into = n as u32;
            Ok(())
        }
        Some(_) => Err(invalid(key, &format!("a whole number from {lo} to {hi}"))),
    }
}

fn abs_path(t: &mut toml::Table, key: &str) -> Result<Option<PathBuf>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(p)) if PathBuf::from(&p).is_absolute() && !p.contains("..") => {
            Ok(Some(PathBuf::from(p)))
        }
        Some(_) => Err(invalid(key, "an absolute path")),
    }
}

/// Is `s` an `owner/name` GitHub repository? Letters, digits, `-`, `_`
/// and `.`, one slash, nothing that could change a request path.
pub fn valid_repo(s: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && !p.starts_with('.')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    matches!(s.split_once('/'), Some((o, n)) if ok(o) && ok(n) && !n.contains('/'))
}

/// A refused value as the error shows it (`toml::Value` has no `Display`
/// without the crate's writer, which the daemon does not ask for).
fn shown(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => format!("{s:?}"),
        other => format!("a {}", other.type_str()),
    }
}

/// A list of device ids, without repeats.
fn device_list(t: &mut toml::Table, key: &str) -> Result<Vec<String>, ConfigError> {
    let want = format!("a list of at most {MAX_SLEEPY} device ids such as \"DV-7\"");
    let mut out: Vec<String> = Vec::new();
    match t.remove(key) {
        None => {}
        Some(toml::Value::Array(a)) if a.len() <= MAX_SLEEPY => {
            for v in a {
                match v {
                    toml::Value::String(d) if kora_core::batch::valid_device(&d) => {
                        if !out.contains(&d) {
                            out.push(d);
                        }
                    }
                    other => return Err(invalid(key, &format!("{want}, not {}", shown(&other)))),
                }
            }
        }
        Some(_) => return Err(invalid(key, &want)),
    }
    Ok(out)
}

/// `accepted_settings = { DV-9 = ["firewall"] }`.
fn accepted_settings(
    t: &mut toml::Table,
) -> Result<BTreeMap<String, BTreeSet<String>>, ConfigError> {
    const KEY: &str = "accepted_settings";
    let names = POSTURE_SETTINGS.join(", ");
    let want = format!(
        "a table of at most {MAX_SLEEPY} device ids to lists of settings ({names}), such as {{ DV-9 = [\"firewall\"] }}"
    );
    let mut out = BTreeMap::new();
    let table = match t.remove(KEY) {
        None => return Ok(out),
        Some(toml::Value::Table(x)) if x.len() <= MAX_SLEEPY => x,
        Some(_) => return Err(invalid(KEY, &want)),
    };
    for (device, list) in table {
        if !kora_core::batch::valid_device(&device) {
            return Err(invalid(KEY, &format!("{want}; unknown device {device:?}")));
        }
        let toml::Value::Array(list) = list else {
            return Err(invalid(KEY, &want));
        };
        let mut set = BTreeSet::new();
        for v in list {
            match v {
                toml::Value::String(s) if POSTURE_SETTINGS.contains(&s.as_str()) => {
                    set.insert(s);
                }
                other => {
                    return Err(invalid(
                        KEY,
                        &format!(
                            "one of {names} for {device}; unknown setting {}",
                            shown(&other)
                        ),
                    ));
                }
            }
        }
        out.insert(device, set);
    }
    Ok(out)
}

fn valid_phone_service(s: &str) -> bool {
    s.len() <= 80
        && s.strip_prefix("notify.mobile_app_").is_some_and(|n| {
            !n.is_empty()
                && n.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
}

/// Parse the `[kora]` table (already taken out of the config file).
pub fn parse(mut t: toml::Table) -> Result<KoraConfig, ConfigError> {
    let mut c = KoraConfig::default();
    boolean(&mut t, "enabled", &mut c.enabled)?;
    boolean(&mut t, "alerts", &mut c.alerts)?;
    boolean(&mut t, "phone", &mut c.phone)?;
    match t.remove("phone_service") {
        None => {}
        // only a phone's own notify service may be called (RL-62)
        Some(toml::Value::String(s)) if valid_phone_service(&s) => c.phone_service = Some(s),
        Some(_) => {
            return Err(invalid(
                "phone_service",
                "a companion app service such as notify.mobile_app_my_phone",
            ));
        }
    }
    match t.remove("portal_url") {
        None => {}
        Some(toml::Value::String(s))
            if s.len() <= 200
                && s.strip_prefix("https://").is_some_and(|h| !h.is_empty())
                && !s.contains(|c: char| c.is_whitespace() || c == '?' || c == '#') =>
        {
            c.portal_url = Some(s.trim_end_matches('/').to_string());
        }
        Some(_) => return Err(invalid("portal_url", "an https address")),
    }
    if c.phone && c.phone_service.is_none() {
        return Err(invalid(
            "phone_service",
            "the phone's notify service when phone is on",
        ));
    }
    boolean(&mut t, "tickets", &mut c.tickets)?;
    boolean(&mut t, "explain", &mut c.explain)?;
    match t.remove("listen") {
        None => {}
        Some(toml::Value::String(s)) => match s.parse::<SocketAddr>() {
            Ok(a) if a.ip().is_loopback() && a.port() != 0 => c.listen = a,
            _ => {
                return Err(invalid(
                    "listen",
                    "a loopback address and port, for example 127.0.0.1:7841 (Caddy serves HTTPS in front of it)",
                ));
            }
        },
        Some(_) => return Err(invalid("listen", "a loopback address and port")),
    }
    int(&mut t, "retention_days", 1, 365, &mut c.retention_days)?;
    int(&mut t, "heartbeat_misses", 1, 20, &mut c.heartbeat_misses)?;
    int(&mut t, "batches_per_min", 1, 600, &mut c.batches_per_min)?;
    int(&mut t, "events_per_min", 10, 100_000, &mut c.events_per_min)?;
    int(
        &mut t,
        "incident_window_min",
        1,
        1440,
        &mut c.incident_window_min,
    )?;
    int(&mut t, "cross_min_devices", 2, 64, &mut c.cross_min_devices)?;
    int(
        &mut t,
        "alert_cooldown_min",
        1,
        10_080,
        &mut c.alert_cooldown_min,
    )?;
    int(&mut t, "tickets_per_hour", 1, 1000, &mut c.tickets_per_hour)?;
    int(&mut t, "raw_mb_per_day", 1, 65_536, &mut c.raw_mb_per_day)?;
    int(&mut t, "lab_every_min", 30, 10_080, &mut c.lab_every_min)?;
    int(&mut t, "lab_max_bundles", 1, 200, &mut c.lab_max_bundles)?;
    int(
        &mut t,
        "explain_calls_per_day",
        1,
        10_000,
        &mut c.explain_calls_per_day,
    )?;
    int(
        &mut t,
        "explain_timeout_s",
        2,
        120,
        &mut c.explain_timeout_s,
    )?;
    c.sleepy_devices = device_list(&mut t, "sleepy_devices")?;
    c.off_on_purpose = device_list(&mut t, "off_on_purpose")?;
    c.accepted_settings = accepted_settings(&mut t)?;
    c.maps_dir = abs_path(&mut t, "maps_dir")?;
    c.lab_token_file = abs_path(&mut t, "lab_token_file")?;
    c.explain_token_file = abs_path(&mut t, "explain_token_file")?;
    match t.remove("explain_users") {
        None => {}
        Some(toml::Value::Array(a)) if a.len() <= MAX_SLEEPY => {
            for v in a {
                match v {
                    toml::Value::String(u)
                        if (2..=40).contains(&u.len())
                            && u.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
                            }) =>
                    {
                        if !c.explain_users.contains(&u) {
                            c.explain_users.push(u);
                        }
                    }
                    _ => {
                        return Err(invalid(
                            "explain_users",
                            "a list of user names of 2 to 40 letters, digits, . _ or -",
                        ));
                    }
                }
            }
        }
        Some(_) => {
            return Err(invalid(
                "explain_users",
                "a list of user names such as \"zelda\"",
            ));
        }
    }
    match t.remove("explain_model") {
        None => {}
        Some(toml::Value::String(m)) if valid_model(&m) => c.explain_model = m,
        Some(_) => {
            return Err(invalid(
                "explain_model",
                "a Workers AI model name such as @cf/google/gemma-4-26b-a4b-it",
            ));
        }
    }
    match t.remove("explain_allow_addresses") {
        None => {}
        Some(toml::Value::Array(a)) if a.len() <= MAX_ALLOW => {
            for v in a {
                match v {
                    toml::Value::String(x) if valid_cidr(&x) => c.explain_allow_addresses.push(x),
                    _ => {
                        return Err(invalid(
                            "explain_allow_addresses",
                            "a list of IPs or CIDRs such as \"192.0.2.0/24\"",
                        ));
                    }
                }
            }
        }
        Some(_) => {
            return Err(invalid(
                "explain_allow_addresses",
                "a list of at most 64 IPs or CIDRs such as \"192.0.2.0/24\"",
            ));
        }
    }
    if c.explain && c.explain_token_file.is_none() {
        return Err(invalid(
            "explain_token_file",
            "the path of a token file when explain is on",
        ));
    }
    match t.remove("lab_repo") {
        None => {}
        Some(toml::Value::String(s)) if s.is_empty() => {}
        Some(toml::Value::String(s)) if valid_repo(&s) => c.lab_repo = Some(s),
        Some(_) => return Err(invalid("lab_repo", "owner/name of a GitHub repository")),
    }
    if c.lab_repo.is_some() && c.lab_token_file.is_none() {
        return Err(invalid(
            "lab_token_file",
            "the path of a token file when lab_repo is set",
        ));
    }
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("kora.{k}")));
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<KoraConfig, ConfigError> {
        parse(s.parse::<toml::Table>().unwrap())
    }

    #[test]
    fn the_phone_is_off_and_takes_only_a_phones_service() {
        assert!(!p("").unwrap().phone);
        assert!(p("phone = true").is_err());
        let c = p("phone = true\nphone_service = \"notify.mobile_app_x_1\"\nportal_url = \"https://a.example/\"").unwrap();
        assert_eq!(c.portal_url.as_deref(), Some("https://a.example"));
        for bad in [
            "light.turn_off",
            "notify.notify",
            "notify.mobile_app_",
            "notify.mobile_app_a/b",
        ] {
            assert!(p(&format!("phone_service = \"{bad}\"")).is_err(), "{bad}");
        }
        assert!(p("portal_url = \"http://a.example\"").is_err());
    }

    #[test]
    fn allow_addresses_must_be_ips_or_cidrs() {
        let c =
            p("explain_allow_addresses = [\"192.0.2.0/24\", \"2001:db8::/32\", \"198.51.100.7\"]")
                .unwrap();
        assert_eq!(c.explain_allow_addresses.len(), 3);
        // the edges of the allowed prefix range
        assert!(p("explain_allow_addresses = [\"198.51.100.0/8\", \"2001:db8::/16\"]").is_ok());
        for bad in [
            "\"any\"",
            "\"192.0.2.0/33\"",
            "\"2001:db8::/129\"",
            "\"192.0.2.0/\"",
            "\"192.0.2.0/-1\"",
            "\"example.com\"",
            "\"192.0.2.0/24 \"",
            "\"0.0.0.0/0x\"",
            "\"0.0.0.0/0\"",
            "\"::/0\"",
            "\"10.0.0.0/7\"",
            "\"2001:db8::/15\"",
            "\"0.0.0.0\"",
            "\"::\"",
            "\"192.0.2.0/024\"",
            "\"192.0.2.0/24\\n\"",
            "\"192.0.2.0 = x\"",
            "5",
        ] {
            assert!(
                p(&format!("explain_allow_addresses = [{bad}]")).is_err(),
                "{bad}"
            );
        }
        assert!(p("explain_allow_addresses = \"192.0.2.0/24\"").is_err());
    }

    #[test]
    fn defaults_and_checks() {
        let c = p("").unwrap();
        assert!(!c.enabled && c.alerts && c.tickets);
        assert_eq!(c.retention_days, 30);
        assert_eq!(c.listen.to_string(), DEFAULT_LISTEN);
        assert!(p("listen = \"0.0.0.0:7841\"").is_err());
        assert!(p("listen = \"192.0.2.1:7841\"").is_err());
        assert!(p("retention_days = 0").is_err());
        assert!(p("nope = 1").is_err());
        assert!(p("lab_repo = \"a/b\"").is_err());
        let c = p("lab_repo = \"a/b\"\nlab_token_file = \"/etc/t\"").unwrap();
        assert_eq!(c.lab_repo.as_deref(), Some("a/b"));
        assert!(p("lab_repo = \"a/../b\"\nlab_token_file = \"/etc/t\"").is_err());
        assert!(p("maps_dir = \"rel\"").is_err());
        assert_eq!(c.tickets_per_hour, 10);
        assert_eq!(p("").unwrap().raw_mb_per_day, 256);
        assert!(p("tickets_per_hour = 0").is_err());
        assert!(p("raw_mb_per_day = 0").is_err());
        assert!(p("raw_mb_per_day = 65537").is_err());
        assert!(c.sleepy_devices.is_empty());
        let c = p("sleepy_devices = [\"DV-7\", \"DV-9\", \"DV-7\"]").unwrap();
        assert_eq!(c.sleepy_devices, vec!["DV-7", "DV-9"]);
        assert!(p("sleepy_devices = [\"DV-07\"]").is_err());
        assert!(p("sleepy_devices = [\"laptop\"]").is_err());
        assert!(p("sleepy_devices = \"DV-7\"").is_err());
        assert!(p("sleepy_devices = [7]").is_err());
        // the hosted explain line is off by default and needs its token path
        assert!(!c.explain && c.explain_calls_per_day == 50 && c.explain_timeout_s == 60);
        assert!(p("explain = true").is_err());
        assert!(
            p("explain = true\nexplain_token_file = \"/t\"")
                .unwrap()
                .explain
        );
        assert!(p("explain_model = \"@cf/a/b/c\"").is_err());
        assert!(p("explain_model = \"gpt-4\"").is_err());
        assert!(p("explain_model = \"@cf/../x\"").is_err());
        assert_eq!(
            p("explain_users = [\"ab\", \"cd\", \"ab\"]")
                .unwrap()
                .explain_users,
            ["ab", "cd"]
        );
        assert!(p("explain_users = [\"a b\"]").is_err());
        assert!(p("explain_users = \"ab\"").is_err());
        assert!(p("explain_calls_per_day = 0").is_err());
        assert!(p("explain_timeout_s = 1").is_err());
        assert!(p("explain_token_file = \"rel\"").is_err());
    }

    #[test]
    fn off_on_purpose_and_accepted_settings_are_strict() {
        let c = p("off_on_purpose = [\"DV-5\", \"DV-5\"]\naccepted_settings = { DV-9 = [\"firewall\", \"filevault\"] }").unwrap();
        assert_eq!(c.off_on_purpose, ["DV-5"]);
        assert_eq!(c.accepted_settings["DV-9"].len(), 2);
        let said = |s: &str| p(s).unwrap_err().to_string();
        assert!(said("off_on_purpose = [\"the box\"]").contains("the box"));
        assert!(said("accepted_settings = { laptop = [\"sip\"] }").contains("unknown device"));
        assert!(said("accepted_settings = { DV-9 = [\"firewal\"] }").contains("unknown setting"));
        assert!(p("accepted_settings = { DV-9 = \"sip\" }").is_err());
        assert!(p("accepted_settings = [\"DV-9\"]").is_err());
    }

    #[test]
    fn every_key_is_documented() {
        let all = "enabled = true\nlisten = \"127.0.0.1:1\"\nretention_days = 2\nheartbeat_misses = 2\nsleepy_devices = [\"DV-7\"]\noff_on_purpose = [\"DV-5\"]\naccepted_settings = { DV-9 = [\"sip\"] }\nbatches_per_min = 2\nevents_per_min = 20\nincident_window_min = 2\ncross_min_devices = 2\nalerts = true\nphone = true\nphone_service = \"notify.mobile_app_x\"\nportal_url = \"https://p.example\"\nalert_cooldown_min = 2\ntickets = true\ntickets_per_hour = 5\nraw_mb_per_day = 10\nmaps_dir = \"/m\"\nlab_repo = \"a/b\"\nlab_token_file = \"/t\"\nlab_every_min = 30\nlab_max_bundles = 2\nexplain = true\nexplain_token_file = \"/e\"\nexplain_users = [\"ab\"]\nexplain_allow_addresses = [\"192.0.2.0/24\"]\nexplain_model = \"@cf/meta/llama-3.1-8b-instruct\"\nexplain_calls_per_day = 5\nexplain_timeout_s = 5\n";
        p(all).unwrap();
        let table: toml::Table = all.parse().unwrap();
        for k in table.keys() {
            assert!(
                KEYS.iter().any(|(kk, _)| *kk == format!("kora.{k}")),
                "{k} is not in KEYS"
            );
        }
        assert_eq!(table.len(), KEYS.len());
    }
}
