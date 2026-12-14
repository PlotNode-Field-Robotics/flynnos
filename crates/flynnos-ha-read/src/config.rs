//! `[ha_read]`: the one config section of the Home Assistant read path.
//!
//! ```toml
//! [ha_read]
//! enabled = false                  # off by default; nothing connects while false
//! host = "ha.lan"                  # Home Assistant's host name or address
//! port = 80                        # no default: the Yellow serves on 80, others on 8123
//! token_file = "/etc/flynnos/ha-read-token"   # absolute; owned by the service user, 0600
//!
//! [[ha_read.tile]]                 # one tile per block; none = nothing shows
//! id = "power"
//! label = "Power"
//! entities = [
//!   "sensor.battery_percent",
//!   { id = "sensor.solar_power", label = "Solar" },
//! ]
//!
//! [[ha_read.meter]]                # one run-time counter becomes maintenance readings
//! entity = "sensor.example_runtime"
//! asset = "AS-1"                   # the asset's meter must already exist
//! meter = "runtime"
//! unit = "h"                       # optional; must match the meter's unit
//! step = 1                         # smallest rise worth recording
//! every_min = 60                   # at most one reading per this many minutes (15 or more)
//! scale = 1                        # Home Assistant's value times this = the meter's unit
//! ```
//!
//! The entity ids named here, and the entities of the `[[ha_read.meter]]`
//! blocks, are the allowlist (RL-62): only these ever cross
//! from Home Assistant, and an empty list shows nothing. The token is never in
//! this file: only the path of a file that holds it (RL-51). The file is read
//! when the reader starts; it must be owned by the user flynnosd runs as and
//! closed to group and others. The value is never logged and never printed by
//! `Debug`.

use std::fmt;
use std::path::{Path, PathBuf};

/// Tiles, entities per tile and entities in all: the tiles row is glanceable.
pub const MAX_TILES: usize = 16;
pub const MAX_ENTITIES_PER_TILE: usize = 8;
pub const MAX_ENTITIES: usize = 64;
/// Run-time counters that feed maintenance meters.
pub const MAX_METERS: usize = 32;
/// The shortest gap between two readings of one meter, in minutes.
pub const MIN_EVERY_MIN: u32 = 15;
/// The longest (a week): a longer gap is a typo, not a plan.
pub const MAX_EVERY_MIN: u32 = 10_080;
/// The longest entity id a meter may name: the ledger keeps a reading's
/// source id (`source.ref`) to this many characters.
pub const METER_ENTITY_MAX: usize = 200;
/// `scale` and `step` are finite and inside these (a counter, not a typo).
pub const MIN_FACTOR: f64 = 1e-9;
pub const MAX_FACTOR: f64 = 1e9;

/// Every key of `[ha_read]` with its type and default, for GEM (`gem-check`)
/// and the template. A test in flynnosd keeps it in step with [`parse`].
pub const KEYS: &[(&str, &str)] = &[
    (
        "ha_read.enabled",
        "true or false, default false; read allowlisted Home Assistant entities for the Portal tiles (read-only)",
    ),
    (
        "ha_read.host",
        "string, required when enabled; Home Assistant's host name or address (plain ws, LAN only)",
    ),
    (
        "ha_read.port",
        "integer 1 to 65535, required when enabled, no default; the port Home Assistant serves on (80 on the Yellow, 8123 elsewhere)",
    ),
    (
        "ha_read.token_file",
        "absolute path, required when enabled; a file holding only a long-lived token of a non-admin Home Assistant user, not readable by group or others",
    ),
    (
        "ha_read.tile[].id",
        "string, required: the tile's short id (a-z, 0-9, _ and -, up to 32); unique",
    ),
    (
        "ha_read.tile[].label",
        "string, default the id; the tile's title (up to 40 characters)",
    ),
    (
        "ha_read.tile[].entities",
        "list of Home Assistant entity ids (like sensor.battery_percent), each a string or { id, label }; the allowlist, at most 8 per tile and 64 in all; none listed = the tile shows nothing",
    ),
    (
        "ha_read.meter[].entity",
        "Home Assistant entity id (like sensor.pump_runtime), required: the counter to read; added to the allowlist; one entity feeds one meter",
    ),
    (
        "ha_read.meter[].asset",
        "asset id like AS-1, required: the asset that owns the meter (it must exist when a reading is written)",
    ),
    (
        "ha_read.meter[].meter",
        "string, required: the asset's meter name (a-z, 0-9 and -, up to 40), like runtime; the meter must already exist on the asset",
    ),
    (
        "ha_read.meter[].unit",
        "string, optional (up to 16 characters): the unit the readings are written in; must match the meter's unit, else the write is refused and the meter is parked",
    ),
    (
        "ha_read.meter[].step",
        "number above 0, default 1: the smallest rise over the last reading worth recording (in the meter's unit)",
    ),
    (
        "ha_read.meter[].every_min",
        "integer 15 to 10080, default 60: at most one reading per this many minutes",
    ),
    (
        "ha_read.meter[].scale",
        "decimal number above 0, default 1: Home Assistant's value times scale is the value in the meter's unit (seconds to hours: 0.000277778)",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityCfg {
    /// Home Assistant's registry entity id (`sensor.battery_percent`).
    pub id: String,
    /// What the tile calls it; defaults to the id.
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileCfg {
    pub id: String,
    pub label: String,
    pub entities: Vec<EntityCfg>,
}

/// One run-time counter that becomes meter readings (`[[ha_read.meter]]`).
/// `step` and `scale` are finite and above zero, so equality is total.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterCfg {
    pub entity: String,
    /// `AS-n`; whether it exists is checked when a reading is written.
    pub asset: String,
    pub meter: String,
    pub unit: Option<String>,
    /// The smallest rise over the last reading worth recording.
    pub step: f64,
    /// At most one reading per this many minutes.
    pub every_min: u32,
    /// Home Assistant's value times this is the meter's value.
    pub scale: f64,
}

impl Eq for MeterCfg {}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct HaRead {
    pub enabled: bool,
    pub host: String,
    /// No default: the port is set on purpose.
    pub port: Option<u16>,
    /// Where the token is read from. Only the path is kept here.
    pub token_file: Option<PathBuf>,
    pub tiles: Vec<TileCfg>,
    pub meters: Vec<MeterCfg>,
}

impl HaRead {
    /// Every allowlisted entity id, once each: the tiles' in tile order, then
    /// the meters' own (they add nothing else).
    pub fn entity_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for t in &self.tiles {
            for e in &t.entities {
                if !v.contains(&e.id) {
                    v.push(e.id.clone());
                }
            }
        }
        for m in &self.meters {
            if !v.contains(&m.entity) {
                v.push(m.entity.clone());
            }
        }
        v
    }

    /// Does the reader have anything to do? Off, or nothing allowlisted: no
    /// connection is made.
    pub fn active(&self) -> bool {
        self.enabled && !self.entity_ids().is_empty()
    }
}

/// Why the section was refused. Same shape as flynnosd's own config errors.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// A key this section does not have (the full dotted name).
    Unknown(String),
    /// A key with a wrong value: its full name and what it must be.
    Invalid { key: String, want: String },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Unknown(k) => write!(f, "unknown config key `{k}`"),
            ConfigError::Invalid { key, want } => write!(f, "config key `{key}` must be {want}"),
        }
    }
}

impl std::error::Error for ConfigError {}

fn invalid(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: format!("ha_read.{key}"),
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

fn valid_host(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

fn valid_tile_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

/// `domain.object_id`: lower-case letters, digits and `_`, one dot.
pub fn valid_entity_id(s: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    s.len() <= 255 && s.split_once('.').is_some_and(|(d, o)| ok(d) && ok(o))
}

fn valid_label(s: &str) -> bool {
    let n = s.chars().count();
    (1..=40).contains(&n) && !s.chars().any(char::is_control)
}

fn entity(v: toml::Value, at: &str) -> Result<EntityCfg, ConfigError> {
    let want = "an entity id like sensor.battery_percent, or { id = \"...\", label = \"...\" }";
    let (id, label) = match v {
        toml::Value::String(s) => (s, None),
        toml::Value::Table(mut t) => {
            let id = match t.remove("id") {
                Some(toml::Value::String(s)) => s,
                _ => return Err(invalid(at, want)),
            };
            let label = match t.remove("label") {
                None => None,
                Some(toml::Value::String(s)) => Some(s),
                Some(_) => return Err(invalid(at, want)),
            };
            if let Some(k) = t.keys().next() {
                return Err(ConfigError::Unknown(format!("ha_read.{at}.{k}")));
            }
            (id, label)
        }
        _ => return Err(invalid(at, want)),
    };
    if !valid_entity_id(&id) {
        return Err(invalid(
            at,
            "entity ids like sensor.battery_percent (lower-case letters, digits and _, one dot)",
        ));
    }
    let label = label.unwrap_or_else(|| id.clone());
    if !valid_label(&label) {
        return Err(invalid(
            at,
            "a label of 1 to 40 characters without control characters",
        ));
    }
    Ok(EntityCfg { id, label })
}

fn tile(v: toml::Value) -> Result<TileCfg, ConfigError> {
    let toml::Value::Table(mut t) = v else {
        return Err(invalid("tile", "[[ha_read.tile]] tables"));
    };
    let id = match t.remove("id") {
        Some(toml::Value::String(s)) if valid_tile_id(&s) => s,
        _ => {
            return Err(invalid(
                "tile[].id",
                "set, 1 to 32 of a-z, 0-9, _ and -, like power",
            ));
        }
    };
    let label = match t.remove("label") {
        None => id.clone(),
        Some(toml::Value::String(s)) if valid_label(&s) => s,
        Some(_) => {
            return Err(invalid(
                "tile[].label",
                "1 to 40 characters without control characters",
            ));
        }
    };
    let list = match t.remove("entities") {
        None => Vec::new(),
        Some(toml::Value::Array(a)) => a,
        Some(_) => return Err(invalid("tile[].entities", "a list of entity ids")),
    };
    if list.len() > MAX_ENTITIES_PER_TILE {
        return Err(invalid(
            "tile[].entities",
            &format!("at most {MAX_ENTITIES_PER_TILE} per tile"),
        ));
    }
    let mut entities: Vec<EntityCfg> = Vec::new();
    for v in list {
        let e = entity(v, "tile[].entities")?;
        if entities.iter().any(|x| x.id == e.id) {
            return Err(invalid("tile[].entities", "free of repeats within a tile"));
        }
        entities.push(e);
    }
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("ha_read.tile[].{k}")));
    }
    Ok(TileCfg {
        id,
        label,
        entities,
    })
}

/// `AS-n`: the asset's display id (no leading zero, as `flynnos-items` reads it).
fn valid_asset_id(s: &str) -> bool {
    s.strip_prefix("AS-").is_some_and(|n| {
        (1..=13).contains(&n.len()) && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// A meter name: a slug, as `add_meter` reads it.
fn valid_meter_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn valid_unit(s: &str) -> bool {
    let n = s.chars().count();
    (1..=16).contains(&n) && !s.chars().any(char::is_control)
}

/// A TOML number (a whole number or a decimal) as a finite `f64` in
/// [`MIN_FACTOR`], [`MAX_FACTOR`].
fn factor(v: Option<toml::Value>, key: &str, want: &str, default: f64) -> Result<f64, ConfigError> {
    let f = match v {
        None => return Ok(default),
        Some(toml::Value::Integer(n)) => n as f64,
        Some(toml::Value::Float(f)) => f,
        Some(_) => return Err(invalid(key, want)),
    };
    if f.is_finite() && (MIN_FACTOR..=MAX_FACTOR).contains(&f) {
        Ok(f)
    } else {
        Err(invalid(key, want))
    }
}

fn meter(v: toml::Value) -> Result<MeterCfg, ConfigError> {
    let toml::Value::Table(mut t) = v else {
        return Err(invalid("meter", "[[ha_read.meter]] tables"));
    };
    let entity = match t.remove("entity") {
        Some(toml::Value::String(s)) if valid_entity_id(&s) && s.len() <= METER_ENTITY_MAX => s,
        _ => {
            return Err(invalid(
                "meter[].entity",
                "set, an entity id like sensor.pump_runtime (lower-case letters, digits and _, one dot, up to 200 characters)",
            ));
        }
    };
    let asset = match t.remove("asset") {
        Some(toml::Value::String(s)) if valid_asset_id(&s) => s,
        _ => return Err(invalid("meter[].asset", "set, an asset id like AS-1")),
    };
    let name = match t.remove("meter") {
        Some(toml::Value::String(s)) if valid_meter_name(&s) => s,
        _ => {
            return Err(invalid(
                "meter[].meter",
                "set, the asset's meter name (a-z, 0-9 and -, up to 40), like runtime",
            ));
        }
    };
    let unit = match t.remove("unit") {
        None => None,
        Some(toml::Value::String(s)) if valid_unit(&s) => Some(s),
        Some(_) => {
            return Err(invalid(
                "meter[].unit",
                "1 to 16 characters without control characters",
            ));
        }
    };
    let step = factor(
        t.remove("step"),
        "meter[].step",
        "a number above 0 (1e-9 to 1e9), default 1",
        1.0,
    )?;
    let scale = factor(
        t.remove("scale"),
        "meter[].scale",
        "a decimal number above 0 (1e-9 to 1e9), default 1",
        1.0,
    )?;
    let every_min = match t.remove("every_min") {
        None => 60,
        Some(toml::Value::Integer(n))
            if (i64::from(MIN_EVERY_MIN)..=i64::from(MAX_EVERY_MIN)).contains(&n) =>
        {
            n as u32
        }
        Some(_) => {
            return Err(invalid(
                "meter[].every_min",
                &format!("a whole number of minutes from {MIN_EVERY_MIN} to {MAX_EVERY_MIN}"),
            ));
        }
    };
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("ha_read.meter[].{k}")));
    }
    Ok(MeterCfg {
        entity,
        asset,
        meter: name,
        unit,
        step,
        every_min,
        scale,
    })
}

/// Parse the `[ha_read]` table (already taken out of the config file).
pub fn parse(mut t: toml::Table) -> Result<HaRead, ConfigError> {
    let mut c = HaRead::default();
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
        Some(toml::Value::Integer(n)) if (1..=65_535).contains(&n) => c.port = Some(n as u16),
        Some(_) => return Err(invalid("port", "a whole number from 1 to 65535")),
    }
    if let Some(p) = string(&mut t, "token_file")? {
        let p = PathBuf::from(p);
        if !p.is_absolute() {
            return Err(invalid("token_file", "an absolute path"));
        }
        c.token_file = Some(p);
    }
    match t.remove("tile") {
        None => {}
        Some(toml::Value::Array(a)) => {
            if a.len() > MAX_TILES {
                return Err(invalid("tile", &format!("at most {MAX_TILES} tiles")));
            }
            for v in a {
                let tl = tile(v)?;
                if c.tiles.iter().any(|x| x.id == tl.id) {
                    return Err(invalid("tile[].id", "unique across tiles"));
                }
                c.tiles.push(tl);
            }
        }
        Some(_) => return Err(invalid("tile", "[[ha_read.tile]] tables")),
    }
    match t.remove("meter") {
        None => {}
        Some(toml::Value::Array(a)) => {
            if a.len() > MAX_METERS {
                return Err(invalid("meter", &format!("at most {MAX_METERS} meters")));
            }
            for v in a {
                let m = meter(v)?;
                if c.meters.iter().any(|x| x.entity == m.entity) {
                    return Err(invalid(
                        "meter[].entity",
                        "one entity for one meter (no entity listed twice)",
                    ));
                }
                if c.meters
                    .iter()
                    .any(|x| x.asset == m.asset && x.meter == m.meter)
                {
                    return Err(invalid(
                        "meter[]",
                        "one entity per asset meter (the same asset and meter listed twice)",
                    ));
                }
                c.meters.push(m);
            }
        }
        Some(_) => return Err(invalid("meter", "[[ha_read.meter]] tables")),
    }
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("ha_read.{k}")));
    }
    if c.entity_ids().len() > MAX_ENTITIES {
        let tiles_alone = HaRead {
            meters: Vec::new(),
            ..c.clone()
        };
        let (key, want) = if tiles_alone.entity_ids().len() > MAX_ENTITIES {
            (
                "tile[].entities",
                format!("at most {MAX_ENTITIES} entities in all"),
            )
        } else {
            (
                "meter[].entity",
                format!("at most {MAX_ENTITIES} entities in all, tiles and meters together"),
            )
        };
        return Err(invalid(key, &want));
    }
    if c.enabled {
        if c.host.is_empty() {
            return Err(invalid("host", "set when ha_read is enabled"));
        }
        if c.port.is_none() {
            return Err(invalid("port", "set when ha_read is enabled (no default)"));
        }
        if c.token_file.is_none() {
            return Err(invalid(
                "token_file",
                "set when ha_read is enabled (the path of the token file)",
            ));
        }
    }
    Ok(c)
}

/// A Home Assistant token. `Debug` never shows it; there is no `Display`.
pub struct Token(String);

impl Token {
    pub fn new(s: impl Into<String>) -> Token {
        Token(s.into())
    }
    /// The one place the value comes out: the login of a connection.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

/// The longest token file read (a token, not a document).
const TOKEN_MAX_BYTES: u64 = 4096;

/// The effective uid of this process: the service user under systemd.
#[cfg(unix)]
#[allow(unsafe_code)]
fn effective_uid() -> u32 {
    // SAFETY: geteuid has no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

/// Read the token file: refused unless it is a plain file owned by the user
/// this service runs as, with no rights for group or others; refused too when
/// empty, too long, not text or holding whitespace inside. The checks are
/// made on the open file itself. The error names the path and the problem,
/// never the content.
pub fn read_token(path: &Path) -> Result<Token, String> {
    use std::io::Read;
    let cannot =
        |e: std::io::Error| format!("cannot read token_file {}: {}", path.display(), e.kind());
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // a FIFO put in its place must not hang the start, and a symlink put
        // in its place is refused (the open fails)
        open.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let f = open.open(path).map_err(cannot)?;
    let md = f.metadata().map_err(cannot)?;
    if !md.is_file() {
        return Err(format!("token_file {} is not a plain file", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if md.uid() != effective_uid() {
            return Err(format!(
                "token_file {} belongs to another user; it must be owned by the user flynnosd runs as (chown flynnos, chmod 600)",
                path.display()
            ));
        }
        if md.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "token_file {} is open to group or others; make it chmod 600",
                path.display()
            ));
        }
    }
    if md.len() > TOKEN_MAX_BYTES {
        return Err(format!("token_file {} is too long", path.display()));
    }
    let mut raw = Vec::new();
    f.take(TOKEN_MAX_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(cannot)?;
    let text = String::from_utf8(raw)
        .map_err(|_| format!("token_file {} is not UTF-8 text", path.display()))?;
    let text = text.trim_end_matches(['\n', '\r']);
    if text.is_empty() {
        return Err(format!("token_file {} is empty", path.display()));
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "token_file {} must hold only the token (no spaces or extra lines)",
            path.display()
        ));
    }
    Ok(Token(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<HaRead, ConfigError> {
        parse(s.parse::<toml::Table>().unwrap())
    }

    const GOOD: &str = r#"
enabled = true
host = "ha.example"
port = 80
token_file = "/etc/t"
[[tile]]
id = "power"
label = "Power"
entities = ["sensor.battery_percent", { id = "sensor.solar_power", label = "Solar" }]
[[tile]]
id = "gen"
entities = ["binary_sensor.generator_running", "sensor.battery_percent"]
"#;

    #[test]
    fn off_and_empty_by_default() {
        let c = p("").unwrap();
        assert!(!c.enabled && !c.active());
        assert!(c.entity_ids().is_empty());
        // enabled with nothing allowlisted: valid, and nothing connects
        let c = p("enabled = true\nhost = \"h\"\nport = 80\ntoken_file = \"/t\"").unwrap();
        assert!(c.enabled && !c.active());
    }

    #[test]
    fn a_good_section_parses_and_lists_each_entity_once() {
        let c = p(GOOD).unwrap();
        assert!(c.active());
        assert_eq!(c.port, Some(80));
        assert_eq!(c.tiles.len(), 2);
        assert_eq!(c.tiles[0].entities[1].label, "Solar");
        assert_eq!(c.tiles[0].entities[0].label, "sensor.battery_percent");
        assert_eq!(c.tiles[1].label, "gen");
        assert_eq!(
            c.entity_ids(),
            vec![
                "sensor.battery_percent",
                "sensor.solar_power",
                "binary_sensor.generator_running"
            ]
        );
    }

    #[test]
    fn enabled_needs_host_port_and_token_file_and_port_has_no_default() {
        for (text, key) in [
            (
                "enabled = true\nport = 80\ntoken_file = \"/t\"",
                "ha_read.host",
            ),
            (
                "enabled = true\nhost = \"h\"\ntoken_file = \"/t\"",
                "ha_read.port",
            ),
            (
                "enabled = true\nhost = \"h\"\nport = 80",
                "ha_read.token_file",
            ),
        ] {
            assert!(
                matches!(p(text), Err(ConfigError::Invalid { key: k, .. }) if k == key),
                "{text}"
            );
        }
    }

    #[test]
    fn bad_values_and_unknown_keys_are_refused_with_full_names() {
        assert_eq!(
            p("nope = 1"),
            Err(ConfigError::Unknown("ha_read.nope".into()))
        );
        // a token is never a config value
        assert!(matches!(p("token = \"x\""), Err(ConfigError::Unknown(_))));
        for bad in [
            "port = 0",
            "port = 70000",
            "host = \"a b\"",
            "token_file = \"rel\"",
            "enabled = 1",
        ] {
            assert!(matches!(p(bad), Err(ConfigError::Invalid { .. })), "{bad}");
        }
        for bad in [
            "[[tile]]\nlabel = \"x\"",
            "[[tile]]\nid = \"Bad Id\"",
            "[[tile]]\nid = \"a\"\nentities = [\"Sensor.x\"]",
            "[[tile]]\nid = \"a\"\nentities = [\"nodot\"]",
            "[[tile]]\nid = \"a\"\nentities = [\"sensor.x\", \"sensor.x\"]",
            "[[tile]]\nid = \"a\"\nentities = [{ id = \"sensor.x\", url = \"u\" }]",
            "[[tile]]\nid = \"a\"\nentities = [3]",
            "[[tile]]\nid = \"a\"\nwhat = 1",
            "[[tile]]\nid = \"a\"\n[[tile]]\nid = \"a\"",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn counts_are_capped() {
        let ents: Vec<String> = (0..9).map(|i| format!("\"sensor.s{i}\"")).collect();
        let text = format!("[[tile]]\nid = \"a\"\nentities = [{}]", ents.join(","));
        assert!(p(&text).is_err());
        let mut text = String::new();
        for i in 0..17 {
            text.push_str(&format!("[[tile]]\nid = \"t{i}\"\n"));
        }
        assert!(p(&text).is_err());
        let mut text = String::new();
        for t in 0..9 {
            let ents: Vec<String> = (0..8).map(|i| format!("\"sensor.t{t}s{i}\"")).collect();
            text.push_str(&format!(
                "[[tile]]\nid = \"t{t}\"\nentities = [{}]\n",
                ents.join(",")
            ));
        }
        assert!(p(&text).is_err(), "72 entities in all");
    }
    const METER: &str =
        "[[meter]]\nentity = \"sensor.example_runtime\"\nasset = \"AS-1\"\nmeter = \"runtime\"\n";

    fn meter_block(entity: &str, asset: &str, meter: &str) -> String {
        format!("[[meter]]\nentity = \"{entity}\"\nasset = \"{asset}\"\nmeter = \"{meter}\"\n")
    }

    #[test]
    fn a_meter_has_defaults_and_widens_the_allowlist_by_its_own_entity() {
        let c = p(METER).unwrap();
        assert_eq!(
            c.meters,
            vec![MeterCfg {
                entity: "sensor.example_runtime".into(),
                asset: "AS-1".into(),
                meter: "runtime".into(),
                unit: None,
                step: 1.0,
                every_min: 60,
                scale: 1.0,
            }]
        );
        // a meter alone is an allowlist: nothing else crosses
        assert_eq!(c.entity_ids(), vec!["sensor.example_runtime"]);
        assert!(!c.active(), "not enabled");
        let on = "enabled = true\nhost = \"h\"\nport = 80\ntoken_file = \"/t\"\n";
        assert!(p(&format!("{on}{METER}")).unwrap().active());
        // tiles first, then meters, each entity once
        let both = format!(
            "{GOOD}{METER}{}",
            meter_block("sensor.battery_percent", "AS-2", "cycles")
        );
        let c = p(&both).unwrap();
        assert_eq!(
            c.entity_ids(),
            vec![
                "sensor.battery_percent",
                "sensor.solar_power",
                "binary_sensor.generator_running",
                "sensor.example_runtime"
            ]
        );
        assert_eq!(c.meters.len(), 2);
    }

    #[test]
    fn every_meter_key_is_read_with_its_type() {
        let c = p(&format!(
            "{METER}unit = \"h\"\nstep = 0.5\nevery_min = 15\nscale = 0.000277778\n"
        ))
        .unwrap();
        let m = &c.meters[0];
        assert_eq!(m.unit.as_deref(), Some("h"));
        assert_eq!(m.step, 0.5);
        assert_eq!(m.every_min, 15);
        // scale is a decimal, as typed
        assert_eq!(m.scale, 0.000277778);
        // whole numbers are fine for step and scale
        let c = p(&format!("{METER}step = 2\nscale = 3\n")).unwrap();
        assert_eq!((c.meters[0].step, c.meters[0].scale), (2.0, 3.0));
    }

    #[test]
    fn bad_meter_values_are_refused_with_the_key_named() {
        for (extra, key) in [
            ("unit = 3\n", "unit"),
            ("unit = \"\"\n", "unit"),
            ("unit = \"a-very-long-unit-text\"\n", "unit"),
            ("step = 0\n", "step"),
            ("step = -1\n", "step"),
            ("step = \"1\"\n", "step"),
            ("step = nan\n", "step"),
            ("step = inf\n", "step"),
            ("step = 1e12\n", "step"),
            ("scale = 0\n", "scale"),
            ("scale = -0.5\n", "scale"),
            ("scale = inf\n", "scale"),
            ("scale = 1e-12\n", "scale"),
            ("scale = true\n", "scale"),
            ("every_min = 14\n", "every_min"),
            ("every_min = 0\n", "every_min"),
            ("every_min = -60\n", "every_min"),
            ("every_min = 10081\n", "every_min"),
            ("every_min = 60.5\n", "every_min"),
            ("every_min = \"60\"\n", "every_min"),
        ] {
            let r = p(&format!("{METER}{extra}"));
            let want = format!("ha_read.meter[].{key}");
            assert!(
                matches!(&r, Err(ConfigError::Invalid { key: k, .. }) if *k == want),
                "{extra:?}: {r:?}"
            );
        }
        // the limits themselves are fine
        assert!(p(&format!("{METER}every_min = 15\n")).is_ok());
        assert!(p(&format!("{METER}every_min = 10080\n")).is_ok());
    }

    #[test]
    fn the_required_meter_keys_have_shapes() {
        for (text, key) in [
            (
                "[[meter]]\nasset = \"AS-1\"\nmeter = \"runtime\"\n".to_string(),
                "entity",
            ),
            (meter_block("Sensor.x", "AS-1", "m"), "entity"),
            (meter_block("nodot", "AS-1", "m"), "entity"),
            // the ledger keeps a reading's source id to 200 characters, so a
            // longer entity id would be refused at every write: say so now
            (
                meter_block(&format!("sensor.{}", "a".repeat(194)), "AS-1", "m"),
                "entity",
            ),
            (
                "[[meter]]\nentity = \"sensor.x\"\nmeter = \"m\"\n".to_string(),
                "asset",
            ),
            (meter_block("sensor.x", "AS-0", "m"), "asset"),
            (meter_block("sensor.x", "AS-007", "m"), "asset"),
            (meter_block("sensor.x", "as-1", "m"), "asset"),
            (meter_block("sensor.x", "PL-1", "m"), "asset"),
            (meter_block("sensor.x", "AS-", "m"), "asset"),
            (meter_block("sensor.x", "AS-1x", "m"), "asset"),
            (
                "[[meter]]\nentity = \"sensor.x\"\nasset = 1\nmeter = \"m\"\n".to_string(),
                "asset",
            ),
            (
                "[[meter]]\nentity = \"sensor.x\"\nasset = \"AS-1\"\n".to_string(),
                "meter",
            ),
            (meter_block("sensor.x", "AS-1", "Run Time"), "meter"),
            (meter_block("sensor.x", "AS-1", "@location"), "meter"),
            (meter_block("sensor.x", "AS-1", ""), "meter"),
        ] {
            let r = p(&text);
            let want = format!("ha_read.meter[].{key}");
            assert!(
                matches!(&r, Err(ConfigError::Invalid { key: k, .. }) if *k == want),
                "{text}: {r:?}"
            );
        }
        // exactly the ledger's limit is fine
        let longest = format!("sensor.{}", "a".repeat(193));
        assert_eq!(longest.len(), METER_ENTITY_MAX);
        assert!(p(&meter_block(&longest, "AS-1", "m")).is_ok());
        // an unknown key names its place; so does a wrong kind of value
        assert_eq!(
            p(&format!("{METER}colour = 1")),
            Err(ConfigError::Unknown("ha_read.meter[].colour".into()))
        );
        assert!(matches!(p("meter = 1"), Err(ConfigError::Invalid { .. })));
        assert!(matches!(p("meter = [1]"), Err(ConfigError::Invalid { .. })));
    }

    #[test]
    fn an_entity_feeds_one_meter_and_a_meter_has_one_entity() {
        let two = |a: (&str, &str, &str), b: (&str, &str, &str)| {
            p(&format!(
                "{}{}",
                meter_block(a.0, a.1, a.2),
                meter_block(b.0, b.1, b.2)
            ))
        };
        let same_entity = two(
            ("sensor.a", "AS-1", "runtime"),
            ("sensor.a", "AS-2", "runtime"),
        );
        assert!(
            matches!(&same_entity, Err(ConfigError::Invalid { key, .. }) if key == "ha_read.meter[].entity"),
            "{same_entity:?}"
        );
        let same_meter = two(
            ("sensor.a", "AS-1", "runtime"),
            ("sensor.b", "AS-1", "runtime"),
        );
        assert!(
            matches!(&same_meter, Err(ConfigError::Invalid { key, .. }) if key == "ha_read.meter[]"),
            "{same_meter:?}"
        );
        // the same meter name on another asset is fine, and so is another
        // meter on the same asset
        assert!(
            two(
                ("sensor.a", "AS-1", "runtime"),
                ("sensor.b", "AS-2", "runtime")
            )
            .is_ok()
        );
        assert!(
            two(
                ("sensor.a", "AS-1", "runtime"),
                ("sensor.b", "AS-1", "cycles")
            )
            .is_ok()
        );
    }

    #[test]
    fn meters_are_capped_and_count_against_the_entity_cap() {
        let many = |n: usize| -> String {
            (0..n)
                .map(|i| meter_block(&format!("sensor.m{i}"), &format!("AS-{}", i + 1), "runtime"))
                .collect()
        };
        assert_eq!(p(&many(MAX_METERS)).unwrap().meters.len(), MAX_METERS);
        let r = p(&many(MAX_METERS + 1));
        assert!(
            matches!(&r, Err(ConfigError::Invalid { key, .. }) if key == "ha_read.meter"),
            "{r:?}"
        );

        // 8 tiles of 8 entities = 64: the allowlist is full; a meter on one
        // of them adds nothing, a meter on a new entity is one too many
        let mut tiles = String::new();
        for t in 0..8 {
            let ents: Vec<String> = (0..8).map(|i| format!("\"sensor.t{t}s{i}\"")).collect();
            tiles.push_str(&format!(
                "[[tile]]\nid = \"t{t}\"\nentities = [{}]\n",
                ents.join(",")
            ));
        }
        assert_eq!(p(&tiles).unwrap().entity_ids().len(), MAX_ENTITIES);
        let shared = format!("{tiles}{}", meter_block("sensor.t0s0", "AS-1", "runtime"));
        assert_eq!(p(&shared).unwrap().entity_ids().len(), MAX_ENTITIES);
        let over = format!("{tiles}{}", meter_block("sensor.new", "AS-1", "runtime"));
        let r = p(&over);
        assert!(
            matches!(&r, Err(ConfigError::Invalid { key, .. }) if key == "ha_read.meter[].entity"),
            "{r:?}"
        );
        // 32 meters and 33 more entities in tiles make 65
        let mut mixed = many(MAX_METERS);
        for t in 0..5 {
            let n = if t == 4 { 1 } else { 8 };
            let ents: Vec<String> = (0..n).map(|i| format!("\"sensor.u{t}s{i}\"")).collect();
            mixed.push_str(&format!(
                "[[tile]]\nid = \"u{t}\"\nentities = [{}]\n",
                ents.join(",")
            ));
        }
        assert!(p(&mixed).is_err(), "32 + 33 = 65");
    }

    #[test]
    fn the_keys_list_names_every_meter_key() {
        for k in [
            "entity",
            "asset",
            "meter",
            "unit",
            "step",
            "every_min",
            "scale",
        ] {
            let full = format!("ha_read.meter[].{k}");
            assert!(KEYS.iter().any(|(n, _)| *n == full), "{full}");
        }
    }

    #[test]
    fn token_debug_is_redacted() {
        let t = Token::new("synthetic-test-value");
        assert_eq!(format!("{t:?}"), "Token(<redacted>)");
    }

    #[cfg(unix)]
    #[test]
    fn the_token_file_must_be_private_plain_and_only_the_token() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ha-read-tok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("t");
        std::fs::write(&f, "synthetic-test-value\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = read_token(&f).unwrap_err();
        assert!(e.contains("open to group or others"), "{e}");
        assert!(!e.contains("synthetic-test-value"));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_token(&f).unwrap().expose(), "synthetic-test-value");
        std::fs::write(&f, "two words\n").unwrap();
        assert!(read_token(&f).is_err());
        std::fs::write(&f, "\n").unwrap();
        assert!(read_token(&f).unwrap_err().contains("empty"));
        assert!(read_token(&dir).is_err());
        assert!(read_token(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
