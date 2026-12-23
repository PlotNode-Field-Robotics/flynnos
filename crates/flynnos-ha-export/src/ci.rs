//! Live CI in Home Assistant (FT-184): PERISCOPE's measured GitHub facts as
//! MQTT-discovery sensors, one HA device per watched repository.
//!
//! ```toml
//! [ci_mqtt]
//! enabled = false                  # off by default; nothing connects while false
//! host = "mqtt.lan"                # the broker (plain MQTT on the LAN, no TLS)
//! port = 1883
//! username = "flynnos-ci"          # optional
//! password_file = "/etc/flynnos/mqtt-ci-password"  # absolute; owned by the service user, 0600
//! topic_prefix = "flynnos/ci"      # state and availability topics live under it
//! discovery_prefix = "homeassistant"
//! interval_s = 60                  # 15..=3600: how often the state is read and published
//! stale_after_s = 600              # 60..=86400: a repository polled longer ago (or whose poll failed) is shown unavailable; at least 2 * interval_s
//! state_file = "/var/lib/flynnos-periscope/state.json"  # default: [sextant].periscope_state
//! ```
//!
//! As for `[ha_export]` the password is never in the config: only the path of
//! a file that holds it (RL-51).
//!
//! What is published, per repository PERISCOPE has measured (a repository
//! that has not been polled yet publishes nothing):
//!
//! | sensor | meaning |
//! |---|---|
//! | queue depth, queued runs, runs in progress | runs GitHub reports as `queued` and `in_progress` (other states, such as `waiting`, are not counted) |
//! | running jobs | the in-progress jobs, each with its name, workflow and runner **label** (never the runner's own name). Unknown (never 0) unless PERISCOPE read the jobs of every unfinished run in its last poll (`jobs_read` in its state) |
//! | `<workflow> on main` | the colour of the newest push run with a verdict on the default branch: `passing` or `failing` |
//! | last observed | when PERISCOPE last finished a full poll of the repository |
//!
//! Hosted runners expose no machine metrics, so none are published or
//! invented. Every state is retained.
//!
//! Freshness is decided per repository. A repository whose own last poll is
//! older than `stale_after_s`, or whose last poll failed, publishes no state
//! and its entities are unavailable (its own availability topic goes
//! `offline`); the other repositories are not affected. The global
//! availability topic (with a last will) is `online` while the publisher runs
//! and can read the saved PERISCOPE state, and `offline` otherwise. Every
//! entity needs both.
//!
//! Privacy: repository names, workflow names, job names and runner labels
//! are sent to the broker retained, so anyone allowed to read those topics
//! can read them. Give the broker user and topics access accordingly.
//!
//! Read-only: the [`Sink`] has no subscribe and the runner never subscribes.

use crate::announced::AnnouncedFile;
use crate::config::{ConfigError, Connection, Password, read_password, valid_host, valid_topic};
use crate::mqtt::{Host, Level, now_epoch, spawn_link};
use crate::publish::{OFFLINE, ONLINE, Sink};
use crate::time::iso_utc;
use rumqttc::{Client, LastWill, MqttOptions, QoS};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 1883;
pub const DEFAULT_TOPIC_PREFIX: &str = "flynnos/ci";
pub const DEFAULT_DISCOVERY_PREFIX: &str = "homeassistant";
pub const DEFAULT_INTERVAL_S: u64 = 60;
pub const DEFAULT_STALE_AFTER_S: u64 = 600;
const INTERVAL_RANGE: (i64, i64) = (15, 3600);
const STALE_RANGE: (i64, i64) = (60, 86_400);

/// Every key of `[ci_mqtt]` with its type and default, for GEM
/// (`gem-check`) and the template. A test keeps it in step with [`parse`].
pub const KEYS: &[(&str, &str)] = &[
    (
        "ci_mqtt.enabled",
        "true or false, default false; publish live CI (from PERISCOPE) to Home Assistant over MQTT",
    ),
    (
        "ci_mqtt.host",
        "string, required when enabled; the MQTT broker's host name or address (plain MQTT, no TLS)",
    ),
    (
        "ci_mqtt.port",
        "integer 1 to 65535, default 1883; the broker's port",
    ),
    (
        "ci_mqtt.username",
        "string, default none; the broker login (the password comes from password_file)",
    ),
    (
        "ci_mqtt.password_file",
        "absolute path, default none; a file holding only the broker password, not readable by group or others (needs username)",
    ),
    (
        "ci_mqtt.topic_prefix",
        "string, default flynnos/ci; the state and availability topics sit under it (no wildcards, no leading or trailing /)",
    ),
    (
        "ci_mqtt.discovery_prefix",
        "string, default homeassistant; Home Assistant's MQTT discovery prefix",
    ),
    (
        "ci_mqtt.interval_s",
        "integer 15 to 3600, default 60; seconds between reads and publishes of PERISCOPE's saved state",
    ),
    (
        "ci_mqtt.stale_after_s",
        "integer 60 to 86400, default 600, at least twice interval_s; a repository whose last PERISCOPE poll is older than this, or failed, is shown as unavailable and no state is published for it",
    ),
    (
        "ci_mqtt.state_file",
        "absolute path, default [sextant].periscope_state; PERISCOPE's saved state.json",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiMqtt {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    /// Where the password is read from. Only the path is kept here.
    pub password_file: Option<PathBuf>,
    pub topic_prefix: String,
    pub discovery_prefix: String,
    pub interval_s: u64,
    pub stale_after_s: u64,
    pub state_file: Option<PathBuf>,
}

impl Default for CiMqtt {
    fn default() -> Self {
        CiMqtt {
            enabled: false,
            host: String::new(),
            port: DEFAULT_PORT,
            username: None,
            password_file: None,
            topic_prefix: DEFAULT_TOPIC_PREFIX.into(),
            discovery_prefix: DEFAULT_DISCOVERY_PREFIX.into(),
            interval_s: DEFAULT_INTERVAL_S,
            stale_after_s: DEFAULT_STALE_AFTER_S,
            state_file: None,
        }
    }
}

fn invalid(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: format!("ci_mqtt.{key}"),
        want: want.into(),
    }
}

fn string(t: &mut toml::Table, key: &str) -> Result<Option<String>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(invalid(key, "a string")),
    }
}

fn int_in(
    t: &mut toml::Table,
    key: &str,
    (lo, hi): (i64, i64),
) -> Result<Option<u64>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::Integer(n)) if (lo..=hi).contains(&n) => Ok(Some(n as u64)),
        Some(_) => Err(invalid(key, &format!("a whole number from {lo} to {hi}"))),
    }
}

fn abs_path(t: &mut toml::Table, key: &str) -> Result<Option<PathBuf>, ConfigError> {
    match string(t, key)? {
        None => Ok(None),
        Some(p) => {
            let p = PathBuf::from(p);
            if p.is_absolute() {
                Ok(Some(p))
            } else {
                Err(invalid(key, "an absolute path"))
            }
        }
    }
}

/// Parse the `[ci_mqtt]` table (already taken out of the config file).
pub fn parse(mut t: toml::Table) -> Result<CiMqtt, ConfigError> {
    let mut c = CiMqtt::default();
    match t.remove("enabled") {
        None => {}
        Some(toml::Value::Boolean(b)) => c.enabled = b,
        Some(_) => return Err(invalid("enabled", "true or false")),
    }
    if let Some(h) = string(&mut t, "host")? {
        if !valid_host(&h) {
            return Err(invalid(
                "host",
                "a host name or address (letters, digits, . - _ :)",
            ));
        }
        c.host = h;
    }
    match t.remove("port") {
        None => {}
        Some(toml::Value::Integer(n)) if (1..=65_535).contains(&n) => c.port = n as u16,
        Some(_) => return Err(invalid("port", "a whole number from 1 to 65535")),
    }
    if let Some(u) = string(&mut t, "username")? {
        if u.is_empty() || u.len() > 128 || u.chars().any(char::is_control) {
            return Err(invalid(
                "username",
                "a short text without control characters",
            ));
        }
        c.username = Some(u);
    }
    c.password_file = abs_path(&mut t, "password_file")?;
    if let Some(p) = string(&mut t, "topic_prefix")? {
        if !valid_topic(&p) {
            return Err(invalid(
                "topic_prefix",
                "plain topic levels like flynnos/ci (no + or #, no empty level, not starting with $)",
            ));
        }
        c.topic_prefix = p;
    }
    if let Some(p) = string(&mut t, "discovery_prefix")? {
        if !valid_topic(&p) {
            return Err(invalid(
                "discovery_prefix",
                "plain topic levels like homeassistant (no + or #, no empty level, not starting with $)",
            ));
        }
        c.discovery_prefix = p;
    }
    if let Some(n) = int_in(&mut t, "interval_s", INTERVAL_RANGE)? {
        c.interval_s = n;
    }
    if let Some(n) = int_in(&mut t, "stale_after_s", STALE_RANGE)? {
        c.stale_after_s = n;
    }
    c.state_file = abs_path(&mut t, "state_file")?;
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("ci_mqtt.{k}")));
    }
    if c.stale_after_s < 2 * c.interval_s {
        return Err(invalid(
            "stale_after_s",
            "at least twice interval_s (one late tick must not mark the data stale)",
        ));
    }
    if c.password_file.is_some() && c.username.is_none() {
        return Err(invalid(
            "password_file",
            "used together with username (MQTT has no password without a user)",
        ));
    }
    if c.enabled && c.host.is_empty() {
        return Err(invalid("host", "set when ci_mqtt is enabled"));
    }
    Ok(c)
}

impl CiMqtt {
    /// Load the password (if configured) and gather the connection settings.
    pub fn connection(&self) -> Result<Connection, String> {
        let password: Option<Password> = match &self.password_file {
            Some(p) => Some(read_password(p)?),
            None => None,
        };
        Ok(Connection {
            host: self.host.clone(),
            port: self.port,
            client_id: "flynnosd-ci-mqtt".into(),
            username: self.username.clone(),
            password,
        })
    }

    pub fn availability_topic(&self) -> String {
        format!("{}/availability", self.topic_prefix)
    }
}

// ---------------------------------------------------------------------
// The measured snapshot, read from PERISCOPE's saved state.json
// ---------------------------------------------------------------------

const MAX_REPOS: usize = 100;
const MAX_WORKFLOWS: usize = 30;
/// The same cap as PERISCOPE's own (`MAX_JOBS`, 30): it saves no more than
/// this and marks the list as not fully read when it cut it, so this cap is
/// never the one that hides a job.
const MAX_JOBS: usize = 30;
const TEXT_CHARS: usize = 80;
/// The largest state file read (a few hundred repositories' worth).
const STATE_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The newest push run with a verdict on the default branch, for one workflow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workflow {
    pub name: String,
    /// A short id safe in a template and a topic (`a-z`, `0-9`, `_`).
    pub slug: String,
    pub passing: bool,
    /// When PERISCOPE last saw this colour, in epoch seconds.
    pub checked_s: i64,
}

/// A job that is running right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningJob {
    pub name: String,
    pub workflow: String,
    /// The runner labels the job asked for, joined by commas
    /// (`ubuntu-latest`, `self-hosted,linux`). Never the runner's own name.
    pub runner_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoCi {
    /// `owner/name`.
    pub repo: String,
    /// Safe in a topic and a discovery object id.
    pub slug: String,
    pub queued: u32,
    pub in_progress: u32,
    pub workflows: Vec<Workflow>,
    pub jobs: Vec<RunningJob>,
    /// Whether PERISCOPE read the jobs of every unfinished run in its last
    /// poll. When false (older state files too), `jobs` is not a measurement
    /// and the running-jobs sensor is published as unknown, never as 0.
    pub jobs_read: bool,
    /// The last poll of this repository failed: its numbers are the last
    /// good ones, not live.
    pub error: bool,
    /// When PERISCOPE last finished a full poll of this repository.
    pub polled_s: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CiSnapshot {
    pub repos: Vec<RepoCi>,
    /// Slugs of repositories that are listed but not fully read yet: they are
    /// not gone, so nothing of theirs is removed.
    pub unread: Vec<String>,
}

fn invisible(c: char) -> bool {
    matches!(c,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{00ad}')
}

/// Outside text made safe to show on one line, and short.
fn text(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_control() || invisible(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    t.trim().chars().take(TEXT_CHARS).collect()
}

/// Lower-case ASCII letters and digits with single underscores between;
/// never empty.
fn slug(s: &str, max: usize, fallback: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.truncate(max);
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        fallback.to_string()
    } else {
        out
    }
}

/// `base`, or `base_2`, `base_3`, ... when taken.
fn unique(taken: &mut BTreeSet<String>, base: String) -> String {
    let mut candidate = base.clone();
    let mut n = 2u32;
    while !taken.insert(candidate.clone()) {
        candidate = format!("{base}_{n}");
        n += 1;
    }
    candidate
}

fn valid_repo(r: &str) -> bool {
    r.len() <= 140
        && r.split_once('/').is_some_and(|(o, n)| {
            !o.is_empty()
                && !n.is_empty()
                && !n.contains('/')
                && r.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
        })
}

impl CiSnapshot {
    /// Read PERISCOPE's saved `state.json` (the `"periscope": 2` format).
    /// Only repositories whose `polled` time is set are included: a value
    /// PERISCOPE never measured is never published.
    pub fn from_state(v: &Value) -> Result<CiSnapshot, String> {
        if v["periscope"] != 2 {
            return Err("not a PERISCOPE state file (format 2)".into());
        }
        let state = v["state"]
            .as_object()
            .ok_or_else(|| "the PERISCOPE state has no repositories".to_string())?;
        let main = v["main"].as_object();
        // the configured repositories too: one not polled yet has no state
        let configured = v["repos"].as_array().into_iter().flatten();
        let names: BTreeSet<&str> = configured
            .filter_map(|c| c["repo"].as_str())
            .chain(state.keys().map(String::as_str))
            .filter(|r| valid_repo(r))
            .collect();
        let mut taken = BTreeSet::new();
        let mut repos = Vec::new();
        let mut unread = Vec::new();
        for repo in names.into_iter().take(MAX_REPOS) {
            let id = unique(&mut taken, slug(repo, 60, "repo"));
            // without main's colours no repository's workflows are known
            if main.is_none() {
                unread.push(id.clone());
            }
            let s = &v["state"][repo];
            let Some(polled_ms) = s["polled"].as_i64() else {
                unread.push(id);
                continue;
            };
            let (mut queued, mut in_progress) = (0u32, 0u32);
            for r in s["runs"].as_array().into_iter().flatten() {
                match r["status"].as_str() {
                    Some("queued") => queued += 1,
                    Some("in_progress") => in_progress += 1,
                    _ => {}
                }
            }
            let prefix = format!("{repo}\u{1f}");
            // sorted by name, whatever order the file keeps them in
            let mut seen: Vec<(&str, bool, i64)> = Vec::new();
            for (k, c) in main.into_iter().flatten() {
                if let (Some(wf), Some(red), Some(at_ms)) = (
                    k.strip_prefix(&prefix),
                    c["red"].as_bool(),
                    c["at"].as_i64(),
                ) {
                    seen.push((wf, red, at_ms));
                }
            }
            seen.sort();
            seen.truncate(MAX_WORKFLOWS);
            let mut wf_taken = BTreeSet::new();
            let workflows = seen
                .into_iter()
                .map(|(wf, red, at_ms)| Workflow {
                    name: text(wf),
                    slug: unique(&mut wf_taken, slug(wf, 40, "workflow")),
                    passing: !red,
                    checked_s: at_ms.div_euclid(1000),
                })
                .collect();
            let jobs = s["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|j| j["status"].as_str() == Some("in_progress"))
                .take(MAX_JOBS)
                .map(|j| RunningJob {
                    name: text(j["job"].as_str().unwrap_or("")),
                    workflow: text(j["workflow"].as_str().unwrap_or("")),
                    runner_label: text(
                        &j["labels"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(","),
                    ),
                })
                .collect();
            repos.push(RepoCi {
                repo: repo.to_string(),
                slug: id,
                queued,
                in_progress,
                workflows,
                jobs,
                jobs_read: s["jobs_read"].as_bool().unwrap_or(false),
                error: s["error"].as_str().is_some_and(|e| !e.is_empty()),
                polled_s: polled_ms.div_euclid(1000),
            });
        }
        Ok(CiSnapshot { repos, unread })
    }

    /// The newest poll time of any repository, in epoch seconds.
    pub fn newest_poll_s(&self) -> Option<i64> {
        self.repos.iter().map(|r| r.polled_s).max()
    }
}

/// Where snapshots come from.
pub trait Source: Send {
    fn read(&mut self) -> Result<CiSnapshot, String>;
}

/// PERISCOPE's `state.json` on disk.
pub struct FileSource(pub PathBuf);

impl Source for FileSource {
    fn read(&mut self) -> Result<CiSnapshot, String> {
        read_state(&self.0)
    }
}

fn read_state(path: &Path) -> Result<CiSnapshot, String> {
    use std::io::Read;
    let cannot = |e: std::io::Error| format!("cannot read {}: {}", path.display(), e.kind());
    let f = std::fs::File::open(path).map_err(cannot)?;
    let mut raw = Vec::new();
    f.take(STATE_MAX_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(cannot)?;
    if raw.len() as u64 > STATE_MAX_BYTES {
        return Err(format!("{} is too large", path.display()));
    }
    let v: Value = serde_json::from_slice(&raw)
        .map_err(|e| format!("{} is not valid JSON ({})", path.display(), json_kind(&e)))?;
    CiSnapshot::from_state(&v)
}

/// The category of a JSON error without its text (which can quote input).
fn json_kind(e: &serde_json::Error) -> &'static str {
    use serde_json::error::Category;
    match e.classify() {
        Category::Io => "io",
        Category::Syntax => "syntax",
        Category::Data => "data",
        Category::Eof => "truncated",
    }
}

// ---------------------------------------------------------------------
// Topics, discovery payloads, state JSON
// ---------------------------------------------------------------------

pub fn node_id(repo: &RepoCi) -> String {
    format!("flynnos_ci_{}", repo.slug)
}

pub fn state_topic(cfg: &CiMqtt, repo: &RepoCi) -> String {
    format!("{}/{}/state", cfg.topic_prefix, repo.slug)
}

pub fn repo_availability_topic(cfg: &CiMqtt, repo: &RepoCi) -> String {
    format!("{}/{}/availability", cfg.topic_prefix, repo.slug)
}

fn discovery_topic(cfg: &CiMqtt, repo: &RepoCi, object: &str) -> String {
    format!(
        "{}/sensor/{}/{object}/config",
        cfg.discovery_prefix,
        node_id(repo)
    )
}

/// The retained state JSON of one repository: every key the discovery
/// templates read, from measured values only.
pub fn state_json(r: &RepoCi) -> Value {
    let workflows: Map<String, Value> = r
        .workflows
        .iter()
        .map(|w| {
            (
                w.slug.clone(),
                json!({
                    "name": w.name,
                    "state": if w.passing { "passing" } else { "failing" },
                    "checked": iso_utc(w.checked_s),
                }),
            )
        })
        .collect();
    json!({
        "queue_depth": r.queued + r.in_progress,
        "queued": r.queued,
        "in_progress": r.in_progress,
        // null (unknown in HA) unless PERISCOPE read every unfinished run's jobs
        "running_jobs": if r.jobs_read { json!(r.jobs.len()) } else { Value::Null },
        "jobs": if r.jobs_read {
            json!(r.jobs.iter().map(|j| json!({
                "name": j.name,
                "workflow": j.workflow,
                "runner_label": j.runner_label,
            })).collect::<Vec<_>>())
        } else {
            Value::Null
        },
        "last_polled": iso_utc(r.polled_s),
        "workflows": workflows,
    })
}

struct Spec {
    object: String,
    name: String,
    template: String,
    unit: Option<&'static str>,
    device_class: Option<&'static str>,
    state_class: Option<&'static str>,
    diagnostic: bool,
    attributes: Option<String>,
}

fn counter(object: &str, name: &str, unit: &'static str) -> Spec {
    Spec {
        object: object.into(),
        name: name.into(),
        template: format!("{{{{ value_json.{object} }}}}"),
        unit: Some(unit),
        device_class: None,
        state_class: Some("measurement"),
        diagnostic: false,
        attributes: None,
    }
}

fn specs(r: &RepoCi) -> Vec<Spec> {
    let mut v = vec![
        counter("queue_depth", "Queue depth", "runs"),
        counter("queued", "Queued runs", "runs"),
        counter("in_progress", "Runs in progress", "runs"),
    ];
    let mut jobs = counter("running_jobs", "Running jobs", "jobs");
    jobs.attributes = Some("{{ {'jobs': value_json.jobs} | tojson }}".into());
    v.push(jobs);
    v.push(Spec {
        object: "last_polled".into(),
        name: "Last observed".into(),
        template: "{{ value_json.last_polled }}".into(),
        unit: None,
        device_class: Some("timestamp"),
        state_class: None,
        diagnostic: true,
        attributes: None,
    });
    for w in &r.workflows {
        v.push(Spec {
            object: format!("main_{}", w.slug),
            name: format!("{} on main", w.name),
            template: format!("{{{{ value_json.workflows['{}'].state }}}}", w.slug),
            unit: None,
            device_class: None,
            state_class: None,
            diagnostic: false,
            attributes: Some(format!(
                "{{{{ value_json.workflows['{}'] | tojson }}}}",
                w.slug
            )),
        });
    }
    v
}

fn discovery_payload(cfg: &CiMqtt, r: &RepoCi, s: &Spec, version: &str) -> Value {
    let node = node_id(r);
    let state = state_topic(cfg, r);
    let mut p = Map::new();
    p.insert("name".into(), json!(s.name));
    p.insert("unique_id".into(), json!(format!("{node}_{}", s.object)));
    p.insert("has_entity_name".into(), json!(true));
    p.insert("state_topic".into(), json!(state));
    p.insert("value_template".into(), json!(s.template));
    if let Some(a) = &s.attributes {
        p.insert("json_attributes_topic".into(), json!(state));
        p.insert("json_attributes_template".into(), json!(a));
    }
    // available only while the publisher is up (global) and this repository's
    // own data is fresh (per repository)
    p.insert(
        "availability".into(),
        json!([
            {"topic": cfg.availability_topic()},
            {"topic": repo_availability_topic(cfg, r)},
        ]),
    );
    p.insert("availability_mode".into(), json!("all"));
    p.insert("payload_available".into(), json!(ONLINE));
    p.insert("payload_not_available".into(), json!(OFFLINE));
    // If the publisher stalls HA marks the entity unavailable by itself.
    p.insert("expire_after".into(), json!(cfg.stale_after_s));
    if let Some(c) = s.device_class {
        p.insert("device_class".into(), json!(c));
    }
    if let Some(u) = s.unit {
        p.insert("unit_of_measurement".into(), json!(u));
    }
    if let Some(c) = s.state_class {
        p.insert("state_class".into(), json!(c));
    }
    if s.diagnostic {
        p.insert("entity_category".into(), json!("diagnostic"));
    }
    p.insert(
        "device".into(),
        json!({
            "identifiers": [node],
            "name": format!("CI {}", r.repo),
            "manufacturer": "FlynnOS",
            "model": "PERISCOPE CI",
            "sw_version": version,
        }),
    );
    p.insert(
        "origin".into(),
        json!({"name": "flynnos-ci-mqtt", "sw_version": version}),
    );
    Value::Object(p)
}

/// Every discovery config (topic and JSON text) of a snapshot.
pub fn discovery_messages(
    cfg: &CiMqtt,
    snap: &CiSnapshot,
    version: &str,
) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for r in &snap.repos {
        for s in specs(r) {
            m.insert(
                discovery_topic(cfg, r, &s.object),
                discovery_payload(cfg, r, &s, version).to_string(),
            );
        }
    }
    m
}

// ---------------------------------------------------------------------
// What goes out and when (against a Sink; tests use a recording one)
// ---------------------------------------------------------------------

pub struct CiPublisher<S: Sink> {
    cfg: CiMqtt,
    sink: S,
    version: &'static str,
    host: Option<Arc<dyn Host>>,
    /// Discovery topic to the payload the broker accepted last (a config is
    /// listed only after its publish was accepted, so a refused one is sent
    /// again on the next tick; an empty one means "to be sent again").
    announced: BTreeMap<String, String>,
    /// State topics that have had a state accepted (kept so they can be cleared).
    state_topics: BTreeSet<String>,
    /// Per-repository availability topic to what was accepted last.
    repo_available: BTreeMap<String, Option<bool>>,
    available: Option<bool>,
    failing: bool,
    problem: Option<String>,
    /// The announced topics on disk (FT-1543).
    file: Option<AnnouncedFile>,
}

impl<S: Sink> CiPublisher<S> {
    pub fn new(cfg: CiMqtt, sink: S, version: &'static str) -> Self {
        CiPublisher {
            cfg,
            sink,
            version,
            host: None,
            announced: BTreeMap::new(),
            state_topics: BTreeSet::new(),
            repo_available: BTreeMap::new(),
            available: None,
            failing: false,
            problem: None,
            file: None,
        }
    }

    /// Keep the announced topics in `path`, and take over those an earlier
    /// run left there, so that what is gone since is removed. Only topics of
    /// this publisher's own repositories are taken over.
    pub fn with_state_file(mut self, path: PathBuf) -> Self {
        let file = AnnouncedFile::open(path);
        let config = format!("{}/sensor/flynnos_ci_", self.cfg.discovery_prefix);
        let own = format!("{}/", self.cfg.topic_prefix);
        for t in file.topics() {
            if t.starts_with(&config) && t.ends_with("/config") {
                self.announced.insert(t.clone(), String::new());
                continue;
            }
            match t.strip_prefix(&own).and_then(|r| r.split_once('/')) {
                Some((_, "state")) => {
                    self.state_topics.insert(t.clone());
                }
                Some((_, "availability")) => {
                    self.repo_available.insert(t.clone(), None);
                }
                _ => {}
            }
        }
        self.file = Some(file);
        self
    }

    fn save_announced(&mut self) {
        let Some(file) = &mut self.file else {
            return;
        };
        let now = self
            .announced
            .keys()
            .chain(&self.state_topics)
            .chain(self.repo_available.keys())
            .cloned()
            .collect();
        if let Err(e) = file.save(now) {
            let msg = format!(
                "ci mqtt: cannot keep the list of announced topics ({})",
                e.kind()
            );
            self.log(Level::Warn, &msg);
        }
    }

    pub fn with_host(mut self, host: Arc<dyn Host>) -> Self {
        self.host = Some(host);
        self
    }

    fn log(&self, level: Level, msg: &str) {
        if let Some(h) = &self.host {
            h.log(level, msg);
        }
    }

    /// Publish one message; true when the sink accepted it. The first
    /// refusal after a good run is logged; the next success re-arms it.
    fn put(&mut self, topic: &str, payload: &str, retain: bool) -> bool {
        if self.sink.publish(topic, payload, retain) {
            self.failing = false;
            true
        } else {
            if !self.failing {
                self.failing = true;
                self.log(
                    Level::Warn,
                    "ci mqtt: a message was not sent (the queue is full or the connection is gone); it is tried again on the next tick",
                );
            }
            false
        }
    }

    /// Run on every (re)connect: everything is sent again, since the broker
    /// may have lost it.
    pub fn on_connect(&mut self, snap: Result<CiSnapshot, String>, now_s: i64) {
        // all is sent again; what was announced is remembered, so that what
        // left meanwhile is removed
        self.announced.values_mut().for_each(String::clear);
        self.repo_available.values_mut().for_each(|v| *v = None);
        self.available = None;
        self.round(snap, now_s);
    }

    /// One scheduled read.
    pub fn tick(&mut self, snap: Result<CiSnapshot, String>, now_s: i64) {
        self.round(snap, now_s);
    }

    /// Freshness is decided per repository: its own last full poll within
    /// `stale_after_s`, and that poll did not fail.
    fn fresh(&self, r: &RepoCi, now_s: i64) -> bool {
        !r.error && now_s.saturating_sub(r.polled_s) <= self.cfg.stale_after_s as i64
    }

    fn round(&mut self, snap: Result<CiSnapshot, String>, now_s: i64) {
        let s = match snap {
            Ok(s) => s,
            Err(e) => {
                self.note(Some(&e));
                // nothing can be vouched for: every entity goes unavailable
                self.set_available(false);
                return;
            }
        };
        // entities exist before their first state; gone ones are removed
        self.sync(&s);
        let mut stale = 0;
        for r in &s.repos {
            let state = state_topic(&self.cfg, r);
            let avail = repo_availability_topic(&self.cfg, r);
            if self.fresh(r, now_s) {
                if self.put(&state, &state_json(r).to_string(), true) {
                    self.state_topics.insert(state);
                    self.set_repo_available(&avail, true);
                }
            } else {
                // a stale or failing repository publishes no state and is
                // marked unavailable; the others are not affected
                stale += 1;
                self.set_repo_available(&avail, false);
            }
        }
        if stale == 0 {
            self.note(None);
        } else {
            self.note(Some(&format!(
                "{stale} of {} repositories have no fresh poll (older than stale_after_s, or the last poll failed); marked unavailable",
                s.repos.len()
            )));
        }
        self.save_announced();
        self.set_available(true);
    }

    fn sync(&mut self, s: &CiSnapshot) {
        let want = discovery_messages(&self.cfg, s, self.version);
        // topics of a repository not read yet stay, whatever `want` says
        let kept: Vec<(String, String)> = s
            .unread
            .iter()
            .map(|u| {
                (
                    format!("/flynnos_ci_{u}/"),
                    format!("{}/{u}/", self.cfg.topic_prefix),
                )
            })
            .collect();
        let stays = |t: &str| {
            kept.iter()
                .any(|(node, own)| t.contains(node.as_str()) || t.starts_with(own.as_str()))
        };
        let gone: Vec<String> = self
            .announced
            .keys()
            .filter(|t| !want.contains_key(*t) && !stays(t))
            .cloned()
            .collect();
        for t in gone {
            // an empty retained payload makes HA delete the entity
            if self.put(&t, "", true) {
                self.announced.remove(&t);
            }
        }
        for (t, p) in want {
            if self.announced.get(&t) != Some(&p) && self.put(&t, &p, true) {
                self.announced.insert(t, p);
            }
        }
        // a repository left the list: its last values must not linger
        let now: BTreeSet<String> = s.repos.iter().map(|r| state_topic(&self.cfg, r)).collect();
        let old: Vec<String> = self
            .state_topics
            .difference(&now)
            .filter(|t| !stays(t))
            .cloned()
            .collect();
        for t in old {
            if self.put(&t, "", true) {
                self.state_topics.remove(&t);
            }
        }
        let now: BTreeSet<String> = s
            .repos
            .iter()
            .map(|r| repo_availability_topic(&self.cfg, r))
            .collect();
        let old: Vec<String> = self
            .repo_available
            .keys()
            .filter(|t| !now.contains(*t))
            .cloned()
            .collect();
        for t in old {
            if stays(&t) {
                // kept, but its retained values must not show as live
                self.set_repo_available(&t, false);
            } else if self.put(&t, "", true) {
                self.repo_available.remove(&t);
            }
        }
    }

    fn set_available(&mut self, on: bool) {
        if self.available != Some(on) {
            let topic = self.cfg.availability_topic();
            if self.put(&topic, if on { ONLINE } else { OFFLINE }, true) {
                self.available = Some(on);
            }
        }
    }

    fn set_repo_available(&mut self, topic: &str, on: bool) {
        if self.repo_available.get(topic) != Some(&Some(on))
            && self.put(topic, if on { ONLINE } else { OFFLINE }, true)
        {
            self.repo_available.insert(topic.to_string(), Some(on));
        }
    }

    /// Log a problem once per distinct text, and its end once.
    fn note(&mut self, problem: Option<&str>) {
        if self.problem.as_deref() == problem {
            return;
        }
        match problem {
            Some(p) => self.log(Level::Warn, &format!("ci mqtt: no fresh data: {p}")),
            None => self.log(Level::Info, "ci mqtt: fresh data again"),
        }
        self.problem = problem.map(str::to_string);
    }

    /// A clean stop: say offline, so HA does not wait for the last will.
    pub fn goodbye(&mut self) {
        let topic = self.cfg.availability_topic();
        self.put(&topic, OFFLINE, true);
        self.available = Some(false);
    }
}

// ---------------------------------------------------------------------
// The MQTT runner
// ---------------------------------------------------------------------

struct MqttSink(Client);

impl Sink for MqttSink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> bool {
        self.0
            .try_publish(topic, QoS::AtLeastOnce, retain, payload.as_bytes())
            .is_ok()
    }
}

/// The client options, last will included. The password is handed to the
/// client here and nowhere else.
fn options(cfg: &CiMqtt, conn: &Connection) -> MqttOptions {
    let mut o = MqttOptions::new(conn.client_id.clone(), conn.host.clone(), conn.port);
    o.set_keep_alive(Duration::from_secs(30));
    o.set_clean_session(true);
    if let Some(u) = &conn.username {
        o.set_credentials(u.clone(), conn.password.as_ref().map_or("", |p| p.expose()));
    }
    o.set_last_will(LastWill::new(
        cfg.availability_topic(),
        OFFLINE,
        QoS::AtLeastOnce,
        true,
    ));
    o
}

/// Start the publisher. An empty list, with nothing connected and nothing
/// read, unless `cfg.enabled`. Returns the threads to join once the host's
/// shutdown is requested.
pub fn start(
    cfg: CiMqtt,
    mut source: Box<dyn Source>,
    version: &'static str,
    host: Arc<dyn Host>,
) -> Result<Vec<JoinHandle<()>>, String> {
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let conn = cfg.connection()?;
    let (client, link) = Client::new(options(&cfg, &conn), 256);
    drop(conn); // the password lives on only inside the client now
    let connected = Arc::new(AtomicBool::new(false));
    let announce = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let link_thread = spawn_link(
        "ci-mqtt-link",
        "ci mqtt",
        link,
        connected.clone(),
        announce.clone(),
        finished.clone(),
        host.clone(),
        None,
    )?;
    let interval = Duration::from_secs(cfg.interval_s);
    let publisher = std::thread::Builder::new()
        .name("ci-mqtt".into())
        .spawn(move || {
            let disconnect = client.clone();
            let mut p = CiPublisher::new(cfg, MqttSink(client), version).with_host(host.clone());
            if let Some(f) = crate::announced::service_file("ci-mqtt-announced.txt") {
                p = p.with_state_file(f);
            }
            let mut next = Instant::now();
            loop {
                if connected.load(Ordering::SeqCst) {
                    let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let now = Instant::now();
                        if announce.swap(false, Ordering::SeqCst) {
                            p.on_connect(source.read(), now_epoch());
                            next = now + interval;
                        } else if now >= next {
                            p.tick(source.read(), now_epoch());
                            next = now + interval;
                        }
                    }));
                    if tick.is_err() {
                        host.log(Level::Error, "ci mqtt: a tick panicked; continuing");
                    }
                }
                if host.sleep(Duration::from_secs(1)) {
                    break;
                }
            }
            if connected.load(Ordering::SeqCst) {
                p.goodbye();
                let _ = disconnect.try_disconnect();
                // give the link thread a moment to flush the goodbye
                std::thread::sleep(Duration::from_millis(300));
            }
            finished.store(true, Ordering::SeqCst);
        })
        .map_err(|e| format!("cannot start the ci mqtt thread: {e}"))?;
    Ok(vec![link_thread, publisher])
}

#[cfg(test)]
mod tests;
