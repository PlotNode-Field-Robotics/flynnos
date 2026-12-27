//! `[ha_export]`: the one config section of the Home Assistant publisher.
//!
//! ```toml
//! [ha_export]
//! enabled = false                  # off by default; nothing connects while false
//! host = "mqtt.lan"                # the broker (plain MQTT on the LAN, no TLS)
//! port = 1883
//! username = "flynnos"             # optional
//! password_file = "/etc/flynnos/mqtt-password"  # absolute; owned by the service user, 0600
//! topic_prefix = "flynnos/arcade"  # state and availability topics live under it
//! discovery_prefix = "homeassistant"  # Home Assistant's MQTT discovery prefix
//! portal_url = "https://portal.example.test/"  # optional; the device page's link to the Portal
//! install_unit = "flynnos-update.service"  # optional; turns on HA's Install button (FT-310)
//! latest_file = "/var/lib/flynnos/arcade-latest"  # optional; the newest signed build, `<sha> <epoch>`
//! ```
//!
//! The password is never in this file: only the path of a file that holds it.
//! The file is read when the publisher starts; it must be owned by the user
//! flynnosd runs as and not be open to group or others. The value is never logged and never printed by `Debug`.

use std::fmt;
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 1883;
pub const DEFAULT_TOPIC_PREFIX: &str = "flynnos/arcade";
pub const DEFAULT_DISCOVERY_PREFIX: &str = "homeassistant";

/// Every key of `[ha_export]` with its type and default, for GEM
/// (`gem-check`) and the template. A test keeps it in step with [`parse`].
pub const KEYS: &[(&str, &str)] = &[
    (
        "ha_export.enabled",
        "true or false, default false; publish FlynnOS status to Home Assistant over MQTT",
    ),
    (
        "ha_export.host",
        "string, required when enabled; the MQTT broker's host name or address (plain MQTT, no TLS)",
    ),
    (
        "ha_export.port",
        "integer 1 to 65535, default 1883; the broker's port",
    ),
    (
        "ha_export.username",
        "string, default none; the broker login (the password comes from password_file)",
    ),
    (
        "ha_export.password_file",
        "absolute path, default none; a file holding only the broker password, not readable by group or others (needs username)",
    ),
    (
        "ha_export.topic_prefix",
        "string, default flynnos/arcade; the state and availability topics sit under it (no wildcards, no leading or trailing /)",
    ),
    (
        "ha_export.discovery_prefix",
        "string, default homeassistant; Home Assistant's MQTT discovery prefix",
    ),
    (
        "ha_export.portal_url",
        "https URL, default none; the Portal's address, shown as the Visit link on the FlynnOS device page in Home Assistant (no query, no fragment, no login in it; none means no link)",
    ),
    (
        "ha_export.install_unit",
        "systemd service name like flynnos-update.service, default none; turns on the Install button in Home Assistant, which starts this one unit (the one inbound MQTT command); none means FlynnOS subscribes to nothing",
    ),
    (
        "ha_export.latest_file",
        "absolute path, default /usr/local/share/flynnos/arcade-latest when install_unit is set; a file holding `<short sha> <build epoch>` of the newest signed build, so Home Assistant can show installed against latest (needs install_unit)",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HaExport {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    /// Where the password is read from. Only the path is kept here.
    pub password_file: Option<PathBuf>,
    pub topic_prefix: String,
    pub discovery_prefix: String,
    /// The Portal's address, for the device page's link. `None`: no link.
    pub portal_url: Option<String>,
    /// The systemd unit the Install button starts. `None`: no button, and
    /// no subscription at all.
    pub install_unit: Option<String>,
    /// Where the newest signed build's stamp is read from.
    pub latest_file: Option<PathBuf>,
}

impl Default for HaExport {
    fn default() -> Self {
        HaExport {
            enabled: false,
            host: String::new(),
            port: DEFAULT_PORT,
            username: None,
            password_file: None,
            topic_prefix: DEFAULT_TOPIC_PREFIX.into(),
            discovery_prefix: DEFAULT_DISCOVERY_PREFIX.into(),
            portal_url: None,
            install_unit: None,
            latest_file: None,
        }
    }
}

/// Where `scripts/arcade-update.sh` writes the newest build.
pub const DEFAULT_LATEST_FILE: &str = "/usr/local/share/flynnos/arcade-latest";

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
        key: format!("ha_export.{key}"),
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

/// A topic prefix is one or more `/`-separated plain levels: no wildcards,
/// no `$` first (those are broker-reserved), no empty level, no spaces.
pub(crate) fn valid_topic(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('$')
        && s.split('/').all(|level| {
            !level.is_empty()
                && level
                    .chars()
                    .all(|c| c.is_ascii_graphic() && !matches!(c, '+' | '#'))
        })
}

pub(crate) fn valid_host(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

/// The Portal link on the device page: `https://host[:port][/path]`. Only
/// https, a plain host, no login, no query and no fragment (the link is
/// shown to anyone who can open the device page, so nothing secret may ride
/// in it).
pub(crate) fn valid_portal_url(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    s.len() <= 256
        && valid_host(host)
        && !host.contains(':')
        && !host.starts_with(['.', '-'])
        && port.is_none_or(|p| {
            !p.is_empty()
                && p.len() <= 5
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u32>().is_ok_and(|n| (1..=65_535).contains(&n))
        })
        && path
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '?' | '#' | '\\' | '"' | '<' | '>'))
}

/// A systemd service name the Install button may start: `name.service`, plain
/// characters only, not starting with `-` (it goes on a command line).
pub(crate) fn valid_install_unit(s: &str) -> bool {
    s.len() <= 100
        && s.strip_suffix(".service").is_some_and(|n| {
            !n.is_empty()
                && !n.starts_with(['-', '.'])
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
        })
}

/// Parse the `[ha_export]` table (already taken out of the config file).
pub fn parse(mut t: toml::Table) -> Result<HaExport, ConfigError> {
    let mut c = HaExport::default();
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
    if let Some(p) = string(&mut t, "password_file")? {
        let p = PathBuf::from(p);
        if !p.is_absolute() {
            return Err(invalid("password_file", "an absolute path"));
        }
        c.password_file = Some(p);
    }
    if let Some(p) = string(&mut t, "topic_prefix")? {
        if !valid_topic(&p) {
            return Err(invalid(
                "topic_prefix",
                "plain topic levels like flynnos/arcade (no + or #, no empty level, not starting with $)",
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
    if let Some(u) = string(&mut t, "portal_url")? {
        if !valid_portal_url(&u) {
            return Err(invalid(
                "portal_url",
                "an https address like https://portal.example.test/ (no login, no ? query, no # fragment)",
            ));
        }
        c.portal_url = Some(u);
    }
    if let Some(u) = string(&mut t, "install_unit")? {
        if !valid_install_unit(&u) {
            return Err(invalid(
                "install_unit",
                "a systemd service name like flynnos-update.service (letters, digits, - _ . @)",
            ));
        }
        c.install_unit = Some(u);
    }
    if let Some(p) = string(&mut t, "latest_file")? {
        let p = PathBuf::from(p);
        if !p.is_absolute() {
            return Err(invalid("latest_file", "an absolute path"));
        }
        c.latest_file = Some(p);
    }
    if let Some(k) = t.keys().next() {
        return Err(ConfigError::Unknown(format!("ha_export.{k}")));
    }
    // Checks that look at the whole section.
    if c.latest_file.is_some() && c.install_unit.is_none() {
        return Err(invalid(
            "latest_file",
            "used together with install_unit (the update entity exists only with the Install button)",
        ));
    }
    if c.install_unit.is_some() && c.latest_file.is_none() {
        c.latest_file = Some(DEFAULT_LATEST_FILE.into());
    }
    if c.password_file.is_some() && c.username.is_none() {
        return Err(invalid(
            "password_file",
            "used together with username (MQTT has no password without a user)",
        ));
    }
    if c.enabled && c.host.is_empty() {
        return Err(invalid("host", "set when ha_export is enabled"));
    }
    Ok(c)
}

/// A password. `Debug` never shows it; there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub fn new(s: impl Into<String>) -> Password {
        Password(s.into())
    }
    /// The one place the value comes out: handed to the MQTT client.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

/// The longest password file read (a password, not a document).
const PASSWORD_MAX_BYTES: u64 = 4096;

/// The effective uid of this process: the service user under systemd.
#[cfg(unix)]
#[allow(unsafe_code)]
fn effective_uid() -> u32 {
    // SAFETY: geteuid has no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

/// Read the password file: refused unless it is a plain file owned by the
/// user this service runs as, with no rights for group or others; refused
/// too when empty, too long or not text. The checks are made on the open
/// file itself, so the file cannot be swapped between check and read. The
/// error names the path and the problem, never the content.
pub fn read_password(path: &Path) -> Result<Password, String> {
    use std::io::Read;
    let cannot =
        |e: std::io::Error| format!("cannot read password_file {}: {}", path.display(), e.kind());
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // a FIFO put in its place must not hang the start
        open.custom_flags(libc::O_NONBLOCK);
    }
    let f = open.open(path).map_err(cannot)?;
    let md = f.metadata().map_err(cannot)?;
    if !md.is_file() {
        return Err(format!(
            "password_file {} is not a plain file",
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if md.uid() != effective_uid() {
            return Err(format!(
                "password_file {} belongs to another user; it must be owned by the user flynnosd runs as (chown flynnos, chmod 600)",
                path.display()
            ));
        }
        if md.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "password_file {} is open to group or others; make it chmod 600",
                path.display()
            ));
        }
    }
    if md.len() > PASSWORD_MAX_BYTES {
        return Err(format!("password_file {} is too long", path.display()));
    }
    let mut raw = Vec::new();
    f.take(PASSWORD_MAX_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(cannot)?;
    let text = String::from_utf8(raw)
        .map_err(|_| format!("password_file {} is not UTF-8 text", path.display()))?;
    let text = text.trim_end_matches(['\n', '\r']);
    if text.is_empty() {
        return Err(format!("password_file {} is empty", path.display()));
    }
    Ok(Password(text.to_string()))
}

/// Everything the MQTT runner needs to connect, with the password loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub host: String,
    pub port: u16,
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<Password>,
}

impl HaExport {
    /// Load the password (if configured) and gather the connection settings.
    pub fn connection(&self) -> Result<Connection, String> {
        let password = match &self.password_file {
            Some(p) => Some(read_password(p)?),
            None => None,
        };
        Ok(Connection {
            host: self.host.clone(),
            port: self.port,
            client_id: "flynnosd-ha-export".into(),
            username: self.username.clone(),
            password,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(s: &str) -> toml::Table {
        s.parse().unwrap()
    }

    #[test]
    fn empty_section_is_off_with_defaults() {
        let c = parse(table("")).unwrap();
        assert!(!c.enabled);
        assert_eq!(c, HaExport::default());
        assert_eq!(c.port, 1883);
        assert_eq!(c.topic_prefix, "flynnos/arcade");
        assert_eq!(c.discovery_prefix, "homeassistant");
    }

    #[test]
    fn full_section() {
        let c = parse(table(
            "enabled = true\nhost = \"mqtt.example\"\nport = 1884\nusername = \"u\"\n\
             password_file = \"/etc/x/pw\"\ntopic_prefix = \"a/b\"\ndiscovery_prefix = \"ha\"\n\
             portal_url = \"https://portal.example.test/\"",
        ))
        .unwrap();
        assert_eq!(
            c.portal_url.as_deref(),
            Some("https://portal.example.test/")
        );
        assert!(c.enabled);
        assert_eq!(c.host, "mqtt.example");
        assert_eq!(c.port, 1884);
        assert_eq!(c.username.as_deref(), Some("u"));
        assert_eq!(c.password_file, Some(PathBuf::from("/etc/x/pw")));
        assert_eq!(c.topic_prefix, "a/b");
        assert_eq!(c.discovery_prefix, "ha");
    }

    #[test]
    fn refuses_bad_values() {
        let bad = |s: &str| parse(table(s)).unwrap_err();
        assert_eq!(
            bad("typo = 1"),
            ConfigError::Unknown("ha_export.typo".into())
        );
        for s in [
            "enabled = \"yes\"",
            "port = 0",
            "port = 70000",
            "port = \"1883\"",
            "host = \"has space\"",
            "host = \"\"",
            "username = \"\"",
            "password_file = \"relative/pw\"",
            "topic_prefix = \"a/#\"",
            "topic_prefix = \"/a\"",
            "topic_prefix = \"a/\"",
            "topic_prefix = \"a//b\"",
            "topic_prefix = \"$SYS/x\"",
            "topic_prefix = \"a b\"",
            "discovery_prefix = \"\"",
        ] {
            assert!(
                matches!(bad(s), ConfigError::Invalid { .. }),
                "`{s}` should be refused"
            );
        }
        // whole-section rules
        assert!(matches!(
            bad("enabled = true"),
            ConfigError::Invalid { key, .. } if key == "ha_export.host"
        ));
        assert!(matches!(
            bad("password_file = \"/x\""),
            ConfigError::Invalid { key, .. } if key == "ha_export.password_file"
        ));
    }

    #[test]
    fn install_unit_and_latest_file() {
        let c = parse(table("")).unwrap();
        assert_eq!(
            (c.install_unit, c.latest_file),
            (None, None),
            "off by default"
        );
        let c = parse(table(
            "install_unit = \"flynnos-update.service\"\nlatest_file = \"/var/lib/x/latest\"",
        ))
        .unwrap();
        assert_eq!(c.install_unit.as_deref(), Some("flynnos-update.service"));
        assert_eq!(c.latest_file, Some(PathBuf::from("/var/lib/x/latest")));
        let c = parse(table("install_unit = \"flynnos-update.service\"")).unwrap();
        assert_eq!(c.latest_file, Some(PathBuf::from(DEFAULT_LATEST_FILE)));
        for bad in [
            "install_unit = \"\"",
            "install_unit = \".service\"",
            "install_unit = \"flynnos-update\"",
            "install_unit = \"flynnos-update.timer\"",
            "install_unit = \"-x.service\"",
            "install_unit = \"a b.service\"",
            "install_unit = \"a;b.service\"",
            "install_unit = \"a/b.service\"",
            "install_unit = 3",
            "install_unit = \"a.service\"\nlatest_file = \"relative\"",
            "latest_file = \"/var/lib/x/latest\"",
        ] {
            assert!(
                matches!(parse(table(bad)).unwrap_err(), ConfigError::Invalid { .. }),
                "`{bad}` should be refused"
            );
        }
    }

    #[test]
    fn portal_url_is_https_only_and_plain() {
        assert_eq!(
            parse(table("")).unwrap().portal_url,
            None,
            "absent: no link"
        );
        for ok in [
            "https://portal.example.test",
            "https://portal.example.test/",
            "https://portal.example.test:8443/",
            "https://192.0.2.7/portal/home",
        ] {
            let c = parse(table(&format!("portal_url = \"{ok}\""))).unwrap();
            assert_eq!(c.portal_url.as_deref(), Some(ok));
        }
        for bad in [
            "",
            "portal.example.test",
            "http://portal.example.test/",
            "ftp://portal.example.test/",
            "javascript:alert(1)",
            "https://",
            "https:///x",
            "https://portal.example.test/?token=x",
            "https://portal.example.test/#frag",
            "https://user:pw@portal.example.test/",
            "https://portal.example.test:0/",
            "https://portal.example.test:99999/",
            "https://portal.example.test:/",
            "https://portal example.test/",
            "https://portal.example.test/a b",
            "https://portal.example.test/\\x",
        ] {
            let err = parse(table(&format!("portal_url = {bad:?}"))).unwrap_err();
            assert!(
                matches!(&err, ConfigError::Invalid { key, .. } if key == "ha_export.portal_url"),
                "`{bad}` should be refused: {err:?}"
            );
        }
        let long = format!("https://portal.example.test/{}", "a".repeat(300));
        assert!(parse(table(&format!("portal_url = {long:?}"))).is_err());
        assert!(parse(table("portal_url = 5")).is_err());
    }

    #[test]
    fn keys_list_is_what_the_parser_reads() {
        for (k, _) in KEYS {
            let key = k.strip_prefix("ha_export.").unwrap();
            // a float is wrong for every key, so a known key fails as Invalid
            let err = parse(table(&format!("{key} = 0.5"))).unwrap_err();
            assert!(matches!(err, ConfigError::Invalid { .. }), "{k}: {err:?}");
        }
        assert_eq!(KEYS.len(), 10);
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ha-export-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    fn write_mode(path: &Path, text: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn password_file_is_read_and_never_printed() {
        let secret = "s3cret-Pa55-w0rd";
        let d = scratch("pw");
        let f = d.join("pw");
        write_mode(&f, &format!("{secret}\n"), 0o600);
        let c = HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            username: Some("u".into()),
            password_file: Some(f.clone()),
            ..HaExport::default()
        };
        let conn = c.connection().unwrap();
        assert_eq!(conn.password.as_ref().unwrap().expose(), secret);
        for shown in [
            format!("{conn:?}"),
            format!("{conn:#?}"),
            format!("{:?}", conn.password),
            format!("{c:?}"),
        ] {
            assert!(!shown.contains(secret), "secret leaked: {shown}");
        }
        assert!(format!("{conn:?}").contains("<redacted>"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn password_file_errors_never_carry_the_content() {
        let secret = "s3cret-Pa55-w0rd";
        let d = scratch("pwerr");
        let open = d.join("open");
        write_mode(&open, secret, 0o644);
        let e = read_password(&open).unwrap_err();
        assert!(e.contains("open to group or others"), "{e}");
        assert!(!e.contains(secret));
        let empty = d.join("empty");
        write_mode(&empty, "\n", 0o600);
        assert!(read_password(&empty).unwrap_err().contains("empty"));
        let bin = d.join("bin");
        std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
        #[allow(clippy::permissions_set_readonly_false)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert!(read_password(&bin).unwrap_err().contains("UTF-8"));
        assert!(
            read_password(&d.join("missing"))
                .unwrap_err()
                .contains("cannot read")
        );
        assert!(read_password(&d).unwrap_err().contains("not a plain file"));
        let long = d.join("long");
        write_mode(&long, &"x".repeat(5000), 0o600);
        assert!(read_password(&long).unwrap_err().contains("too long"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
