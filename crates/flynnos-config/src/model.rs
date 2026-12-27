//! `flynnos.toml`: parse, check, per-machine merge, and the generated files.
//!
//! ```toml
//! schema = 1
//!
//! [home]
//! time_zone = "America/Phoenix"
//!
//! [service]                 # flynnosd.toml, minus time_zone and [[device]]
//! data_dir = "/var/lib/flynnos"
//! [service.log]
//! level = "info"
//!
//! [[device]]                # flynnosd.toml's [[device]]
//! id = "ha"
//! plugin = "home-assistant"
//!
//! [plugin]                  # read by flynnos-pin, not generated into a file
//! plugin_connector_url = "https://mcp.example.test"
//!
//! [machine.arcade]          # overrides for one machine
//! runs = ["flynnosd"]
//! [machine.arcade.service.log]
//! level = "debug"
//! ```
//!
//! Merge rule, one for every key: base, then `[machine.NAME]`. Tables merge
//! deeply; a scalar or a list in the machine section replaces the base value
//! (so `[[machine.NAME.device]]` replaces the whole device list). No
//! conditionals, no templates, no computed values.

use std::fmt;

pub use toml::Table;
use toml::Value;

/// The only schema version so far.
pub const SCHEMA_VERSION: i64 = 1;

/// The files a machine can generate, in the order they are written.
pub const COMPONENTS: &[&str] = &["flynnosd"];

/// The Mac app's generated file. Never made any more, but generations recorded
/// before the app was removed can still list it.
pub(crate) const RETIRED_COMPONENT: &str = "portal";

/// Sections only the native Mac app read. It was removed (F-056), so a file
/// that still has one is told to drop it instead of a bare "unknown key".
const RETIRED_KEYS: &[&str] = &["connectors", "portal"];

const TOP_KEYS: &[&str] = &["schema", "home", "service", "device", "plugin", "machine"];
const OVERLAY_KEYS: &[&str] = &["runs", "home", "service", "device", "plugin"];

/// The removed nightly copy's section (FT-1784). A file that still has one
/// works as before: the section is taken out and [`Config::notes`] says so.
const LEFTOVER_KEY: &str = "copy";

/// Why a file was refused: where, and what is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub at: String,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

impl std::error::Error for Problem {}

pub(crate) fn problem(at: impl Into<String>, message: impl Into<String>) -> Problem {
    Problem {
        at: at.into(),
        message: message.into(),
    }
}

/// A machine name: lower-case letters, digits and `-`, starting with a letter.
pub fn valid_machine(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= 32
        && c.next().is_some_and(|x| x.is_ascii_lowercase())
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '-')
}

/// One generated file for one machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    /// `flynnosd`, the one file generated today.
    pub name: &'static str,
    /// The content as a table: what plans compare.
    pub table: Table,
    /// The text written to disk: a header, then the table.
    pub text: String,
}

/// `flynnos.toml` resolved for one machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub machine: String,
    pub components: Vec<Component>,
}

/// A parsed `flynnos.toml` that passed the structure checks.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    root: Table,
    notes: Vec<String>,
}

fn table_of<'a>(v: &'a Value, at: &str) -> Result<&'a Table, Problem> {
    v.as_table().ok_or_else(|| problem(at, "must be a table"))
}

/// Refuse a section only the removed Mac app read, saying what to do.
fn no_retired_keys(t: &Table, at: &str) -> Result<(), Problem> {
    match RETIRED_KEYS.iter().find(|k| t.contains_key(**k)) {
        Some(k) => Err(problem(
            format!("{at}{}{k}", if at.is_empty() { "" } else { "." }),
            "was for the native Mac app, which is gone (F-056): delete this section (the web Portal's settings are [service.portal])",
        )),
        None => Ok(()),
    }
}

/// Take every `copy` section out of the file: where it was, and what it held.
fn take_leftovers(root: &mut Table) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = root
        .remove(LEFTOVER_KEY)
        .map(|v| (LEFTOVER_KEY.to_string(), v))
        .into_iter()
        .collect();
    if let Some(Value::Table(machines)) = root.get_mut("machine") {
        for (name, m) in machines.iter_mut() {
            if let Value::Table(m) = m
                && let Some(v) = m.remove(LEFTOVER_KEY)
            {
                out.push((format!("machine.{name}.{LEFTOVER_KEY}"), v));
            }
        }
    }
    out
}

fn only_keys(t: &Table, allowed: &[&str], at: &str) -> Result<(), Problem> {
    match t.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(problem(
            format!("{at}{}{k}", if at.is_empty() { "" } else { "." }),
            format!("unknown key (known here: {})", allowed.join(", ")),
        )),
        None => Ok(()),
    }
}

impl Config {
    /// Parse and check the structure: TOML syntax, `schema`, known sections,
    /// machine names, and no secret-looking strings. The generated files are
    /// checked against the real types in [`Config::resolve`] and
    /// [`Config::check`].
    pub fn parse(text: &str) -> Result<Config, Problem> {
        let mut root: Table = text.parse().map_err(|e: toml::de::Error| {
            problem("flynnos.toml", format!("not valid TOML: {e}"))
        })?;
        match root.get("schema") {
            Some(Value::Integer(SCHEMA_VERSION)) => {}
            Some(_) => {
                return Err(problem(
                    "schema",
                    format!("must be {SCHEMA_VERSION} (the only version this build knows)"),
                ));
            }
            None => {
                return Err(problem(
                    "schema",
                    format!("is required: start the file with `schema = {SCHEMA_VERSION}`"),
                ));
            }
        }
        let leftovers = take_leftovers(&mut root);
        no_retired_keys(&root, "")?;
        only_keys(&root, TOP_KEYS, "")?;
        check_section_shapes(&root, "")?;
        if let Some(m) = root.get("machine") {
            for (name, v) in table_of(m, "machine")? {
                let at = format!("machine.{name}");
                if !valid_machine(name) {
                    return Err(problem(
                        at,
                        "a machine name is lower-case letters, digits and `-`, starting with a letter",
                    ));
                }
                let t = table_of(v, &at)?;
                no_retired_keys(t, &at)?;
                only_keys(t, OVERLAY_KEYS, &at)?;
                check_section_shapes(t, &at)?;
                if let Some(r) = t.get("runs") {
                    check_runs(r, &format!("{at}.runs"))?;
                }
            }
        }
        scan_secrets(&Value::Table(root.clone()), "")?;
        let mut notes = Vec::new();
        for (at, v) in leftovers {
            scan_secrets(&v, &at)?;
            notes.push(format!(
                "[{at}] is no longer used, you can delete it (plugin_connector_url, if it is there, goes in [plugin] now)"
            ));
        }
        Ok(Config { root, notes })
    }

    /// The machines named in `[machine.*]`.
    pub fn machines(&self) -> Vec<String> {
        match self.root.get("machine") {
            Some(Value::Table(m)) => m.keys().cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// Plain notes about sections this build no longer reads: nothing is wrong,
    /// they can go.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Resolve for `machine` and check every generated file against the real
    /// type that reads it. A name that no `[machine.*]` section declares
    /// is refused when the file declares any (a typo must not quietly give
    /// the base); with none declared, every machine gets the base.
    pub fn resolve(&self, machine: &str) -> Result<Resolved, Problem> {
        let declared = self.machines();
        if !valid_machine(machine) {
            return Err(problem(
                "machine",
                format!("`{machine}` is not a machine name"),
            ));
        }
        if !declared.is_empty() && !declared.iter().any(|m| m == machine) {
            return Err(problem(
                "machine",
                format!(
                    "`{machine}` has no [machine.{machine}] section (known: {})",
                    declared.join(", ")
                ),
            ));
        }
        let mut merged = self.root.clone();
        merged.remove("machine");
        merged.remove("schema");
        let mut runs: Vec<String> = COMPONENTS.iter().map(|s| (*s).to_string()).collect();
        if let Some(Value::Table(m)) = self.root.get("machine")
            && let Some(Value::Table(overlay)) = m.get(machine)
        {
            let mut overlay = overlay.clone();
            if let Some(Value::Array(r)) = overlay.remove("runs") {
                runs = r
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
            }
            merge(&mut merged, &overlay);
        }
        let mut components = Vec::new();
        for name in COMPONENTS {
            if runs.iter().any(|r| r == name) {
                components.push(render(name, &merged, machine)?);
            }
        }
        Ok(Resolved {
            machine: machine.to_string(),
            components,
        })
    }

    /// Check the whole file: the base alone (when no machine is declared) and
    /// every declared machine.
    pub fn check(&self) -> Result<(), Problem> {
        let machines = self.machines();
        if machines.is_empty() {
            self.resolve("base")?;
        }
        for m in machines {
            self.resolve(&m)?;
        }
        Ok(())
    }
}

fn check_runs(v: &Value, at: &str) -> Result<(), Problem> {
    let Value::Array(a) = v else {
        return Err(problem(at, "must be a list like [\"flynnosd\"]"));
    };
    for x in a {
        match x.as_str() {
            Some(s) if COMPONENTS.contains(&s) => {}
            Some(RETIRED_COMPONENT) => {
                return Err(problem(
                    at,
                    "`portal` was for the native Mac app, which is gone (F-056): delete it from this list",
                ));
            }
            _ => {
                return Err(problem(
                    at,
                    format!("every entry must be one of: {}", COMPONENTS.join(", ")),
                ));
            }
        }
    }
    Ok(())
}

/// The shape of each known section (table or list of tables), base and overlay.
fn check_section_shapes(t: &Table, at: &str) -> Result<(), Problem> {
    let p = |k: &str| {
        if at.is_empty() {
            k.to_string()
        } else {
            format!("{at}.{k}")
        }
    };
    if let Some(h) = t.get("home") {
        let ht = table_of(h, &p("home"))?;
        only_keys(ht, &["time_zone"], &p("home"))?;
        if let Some(z) = ht.get("time_zone")
            && !z.is_str()
        {
            return Err(problem(p("home.time_zone"), "must be a string"));
        }
    }
    if let Some(s) = t.get("service") {
        // [service] is flynnosd.toml's own tables and keys, carried as they
        // are (log, health, store, remote, portal, ssh, ha_export, sextant,
        // records, up, target ...). There is no second list of them here that
        // could drift: flynnosd's own parser has the last word when the file
        // is generated, and refuses an unknown one. Only the two keys that
        // sit elsewhere in flynnos.toml are turned away here.
        let st = table_of(s, &p("service"))?;
        for (k, why) in [
            ("time_zone", "the time zone lives in [home]"),
            ("device", "devices are [[device]], not part of [service]"),
        ] {
            if st.contains_key(k) {
                return Err(problem(p(&format!("service.{k}")), why));
            }
        }
    }
    match t.get("device") {
        None => {}
        Some(Value::Array(a)) if a.iter().all(Value::is_table) => {}
        Some(_) => return Err(problem(p("device"), "must be [[device]] tables")),
    }
    // [plugin] is read by flynnos-pin, which has the last word on its keys
    if let Some(c) = t.get("plugin") {
        flynnos_pin::config::parse(table_of(c, &p("plugin"))?)
            .map_err(|e| problem(p(&format!("plugin.{}", e.key)), e.to_string()))?;
    }
    Ok(())
}

/// Deep merge: tables merge, anything else in `over` replaces.
pub fn merge(base: &mut Table, over: &Table) {
    for (k, v) in over {
        match (base.get_mut(k), v) {
            (Some(Value::Table(b)), Value::Table(o)) => merge(b, o),
            _ => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Whole words (segments of a key split on `_`, `-` and `.`) that mark a key
/// as holding a secret.
const SECRET_SEGMENTS: &[&str] = &[
    "token",
    "password",
    "passwd",
    "pass",
    "pwd",
    "passphrase",
    "secret",
    "psk",
    "key",
    "apikey",
    "auth",
    "bearer",
    "cookie",
];
/// A key ending in one of these only names or points at a secret
/// (`token_file`, `key_ref`, `secret_name`): its value is not one.
const NAMING_SEGMENTS: &[&str] = &["file", "ref", "name", "names", "path", "id", "env"];
const SECRET_PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "sk-",
    "xoxb-",
    "xoxp-",
    "akia",
    "eyj",
    "-----begin",
];

fn is_uuid(s: &str) -> bool {
    let p: Vec<&str> = s.split('-').collect();
    p.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&p)
            .all(|(n, x)| x.len() == *n && x.chars().all(|c| c.is_ascii_hexdigit()))
}

pub(crate) fn secret_key(k: &str) -> bool {
    // `credential` and `[sextant].card_key` hold a secret's NAME; the daemon
    // checks that it is a name (letters, digits, . _ -) and not a key.
    if k == "credential" || k == "card_key" {
        return false;
    }
    let seg: Vec<String> = k
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|x| !x.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if seg
        .last()
        .is_some_and(|l| NAMING_SEGMENTS.contains(&l.as_str()))
    {
        return false;
    }
    seg.iter().any(|x| SECRET_SEGMENTS.contains(&x.as_str()))
}

pub(crate) fn secret_string(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    if SECRET_PREFIXES.iter().any(|p| l.starts_with(p)) {
        return true;
    }
    // user:password@host in a URL
    if let Some((_, rest)) = s.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if let Some((userinfo, _)) = authority.rsplit_once('@')
            && userinfo.contains(':')
        {
            return true;
        }
    }
    // a long unbroken run of letters and digits (hex, base64, base64url);
    // paths, hostnames (they have dots) and UUIDs are not secrets
    let path_like = s.starts_with(['/', '~', '.']);
    s.len() >= 32
        && !path_like
        && !is_uuid(s)
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '=' | '/'))
        && s.chars().any(|c| c.is_ascii_digit())
        && s.chars().any(|c| c.is_ascii_alphabetic())
}

/// F-017 #6: secrets by name only. Every value type is looked at: a value of
/// any kind (text, number, list) under a key that sounds like a secret, a
/// string shaped like a known token, a password in a URL, and a long run of
/// letters and digits are all refused. A credential is named with
/// `credential = "name"`; keys like `token_file` or `key_ref` may name one.
fn scan_secrets(v: &Value, at: &str) -> Result<(), Problem> {
    let refuse = |p: &str| {
        problem(
            p,
            "looks like a secret value; secrets are named here, never written (name it with credential = \"name\"; the value stays in the Keychain or the ARCADE secret store)",
        )
    };
    match v {
        Value::Table(t) => {
            for (k, x) in t {
                let p = if at.is_empty() {
                    k.clone()
                } else {
                    format!("{at}.{k}")
                };
                let empty = matches!(x, Value::Array(a) if a.is_empty())
                    || matches!(x, Value::Table(_) | Value::Boolean(_));
                if !empty && secret_key(k) {
                    return Err(refuse(&p));
                }
                scan_secrets(x, &p)?;
            }
            Ok(())
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                scan_secrets(x, &format!("{at}[{i}]"))?;
            }
            Ok(())
        }
        Value::String(s) if secret_string(s) => Err(refuse(at)),
        _ => Ok(()),
    }
}

const HINT: &str = "(key names are flynnosd.toml's; in flynnos.toml they sit under [service], the time zone under [home], devices as [[device]])";

fn render(name: &'static str, merged: &Table, machine: &str) -> Result<Component, Problem> {
    let mut t = Table::new();
    if let Some(Value::Table(h)) = merged.get("home")
        && let Some(z) = h.get("time_zone")
    {
        t.insert("time_zone".into(), z.clone());
    }
    if let Some(Value::Table(s)) = merged.get("service") {
        for (k, v) in s {
            t.insert(k.clone(), v.clone());
        }
    }
    if let Some(d) = merged.get("device") {
        t.insert("device".into(), d.clone());
    }
    let body = toml::to_string(&t)
        .map_err(|e| problem(format!("{name}.toml"), format!("cannot be written: {e}")))?;
    let text = format!(
        "# Generated by `flynnos apply` from flynnos.toml for the machine `{machine}`.\n# Do not edit this file: edit flynnos.toml and apply again.\n\n{body}"
    );
    // The real type that reads the file has the last word.
    let cfg = flynnosd::config::Config::parse(&text).map_err(|e| {
        problem(
            format!("flynnosd.toml for machine `{machine}`"),
            format!("{e} {HINT}"),
        )
    })?;
    dry_start(&cfg).map_err(|e| {
        problem(
            format!("flynnosd.toml for machine `{machine}`"),
            format!("the service would not start: {e}"),
        )
    })?;
    Ok(Component {
        name,
        table: t,
        text,
    })
}

/// Build the device hub the way `flynnosd` does at start (plugin names,
/// device checks), against a throwaway data dir, so a config the service
/// would refuse is refused here. `linux-host` devices are left out: that
/// plugin was removed (FT-1723), and building one would only log that it
/// is ignored.
fn dry_start(cfg: &flynnosd::config::Config) -> Result<(), String> {
    let mut c = cfg.clone();
    c.devices.retain(|d| d.plugin != "linux-host");
    if c.devices.is_empty() {
        return Ok(());
    }
    let dir = std::env::temp_dir().join(format!(
        "flynnos-dry-start-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    crate::store::private_dir(&dir)?;
    let r = flynnosd::devices::build(&c, &dir).map(|_| ());
    let _ = std::fs::remove_dir_all(&dir);
    r
}
