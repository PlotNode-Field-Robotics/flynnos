//! `[[device]]` sections of `flynnos.toml` (F-017, devices.md §4.2).
//!
//! ```toml
//! [[device]]
//! id = "ha"
//! plugin = "home-assistant"
//! [device.native]
//! url = "http://homeassistant.local:8123"
//! credential = "ha.admin-token"      # a name, never a value (F-017 #6)
//! [device.ssh]
//! host = "homeassistant.local"
//! ```
//!
//! Everything is checked here against real types: an unknown key is an
//! error naming its place, a credential must be a name, and a host or URL
//! cannot smuggle a password or an ssh option. Any other table
//! (`[device.eg4]`) is the plugin's own section; the plugin checks it
//! ([`crate::DevicePlugin::check_settings`]).

use serde_json::Value;
use std::collections::BTreeMap;

/// The native door of a device: its own API, MCP server or MQTT broker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeDoor {
    /// `http://` or `https://` base URL (no user info).
    pub url: Option<String>,
    /// Path of the device's MCP endpoint, for example `/api/mcp`.
    pub mcp: Option<String>,
    /// `host:port` of an MQTT broker.
    pub mqtt: Option<String>,
    /// The name of the credential in the secrets store.
    pub credential: Option<String>,
}

/// The ssh door. The principals (`<id>-ops`, `<id>-logs`, `<id>-shell`) are
/// derived from the device id, not configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshDoor {
    pub host: String,
    pub port: u16,
    /// The account the cert logs in as (the device maps the principals to
    /// it with `AuthorizedPrincipalsFile`). Default [`DEFAULT_SSH_USER`].
    pub user: String,
    /// The runner on the device: the forced command of `-ops` certs, with
    /// `ops` appended, and of `-logs` certs, with `logs`. Default
    /// [`DEFAULT_RUNNER`].
    pub runner: String,
}

pub const DEFAULT_SSH_USER: &str = "flynnos";
pub const DEFAULT_RUNNER: &str = "/usr/local/bin/flynnos-run";

/// A login name: lower-case letters, digits, `_` and `-`, not starting with `-`.
pub fn valid_user(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= 32
        && c.next().is_some_and(|x| x.is_ascii_lowercase() || x == '_')
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || matches!(x, '_' | '-'))
}

/// An absolute path made of letters, digits and `/ . _ -`.
pub fn valid_runner_path(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 128
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
}

/// One configured device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceConfig {
    pub id: String,
    pub plugin: String,
    pub native: Option<NativeDoor>,
    pub ssh: Option<SshDoor>,
    /// The plugin's own sections (`eg4`, ...), as JSON.
    pub settings: BTreeMap<String, Value>,
}

/// Why the config was refused: where, and what is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub at: String,
    pub message: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

impl std::error::Error for ConfigError {}

fn err(at: impl Into<String>, message: impl Into<String>) -> ConfigError {
    ConfigError {
        at: at.into(),
        message: message.into(),
    }
}

/// A device id: lower-case letters, digits and `-`, starting with a letter.
pub fn valid_id(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= 32
        && c.next().is_some_and(|x| x.is_ascii_lowercase())
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '-')
}

/// A credential name: letters, digits, `.`, `_`, `-`; never a value.
pub fn valid_credential_name(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= 64
        && c.next().is_some_and(|x| x.is_ascii_alphanumeric())
        && c.all(|x| x.is_ascii_alphanumeric() || matches!(x, '.' | '_' | '-'))
}

/// A host name or address as ssh takes it: it can't start with `-` (an
/// option) and holds no space, quote or `@`.
pub fn valid_host(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_'))
}

fn text(at: &str, key: &str, v: &toml::Value) -> Result<String, ConfigError> {
    match v {
        toml::Value::String(s) if !s.is_empty() && !s.chars().any(char::is_control) => {
            Ok(s.clone())
        }
        _ => Err(err(
            format!("{at}.{key}"),
            "must be a non-empty text with no control characters",
        )),
    }
}

fn table<'a>(at: &str, v: &'a toml::Value) -> Result<&'a toml::Table, ConfigError> {
    v.as_table().ok_or_else(|| err(at, "must be a table"))
}

fn native(at: &str, v: &toml::Value) -> Result<NativeDoor, ConfigError> {
    let t = table(at, v)?;
    let mut n = NativeDoor::default();
    for (k, val) in t {
        let s = text(at, k, val)?;
        let here = format!("{at}.{k}");
        match k.as_str() {
            "url" => {
                let rest = s
                    .strip_prefix("http://")
                    .or_else(|| s.strip_prefix("https://"))
                    .ok_or_else(|| err(&here, "must start with http:// or https://"))?;
                let authority = rest.split('/').next().unwrap_or("");
                if authority.is_empty()
                    || authority.contains('@')
                    || s.contains(char::is_whitespace)
                {
                    return Err(err(
                        &here,
                        "needs a host and no user info or spaces (credentials are named, never written here)",
                    ));
                }
                n.url = Some(s);
            }
            "mcp" => {
                if !s.starts_with('/') || s.contains(char::is_whitespace) {
                    return Err(err(&here, "must be a path starting with /"));
                }
                n.mcp = Some(s);
            }
            "mqtt" => {
                let ok = s
                    .rsplit_once(':')
                    .is_some_and(|(h, p)| valid_host(h) && p.parse::<u16>().is_ok_and(|p| p != 0));
                if !ok {
                    return Err(err(&here, "must be host:port"));
                }
                n.mqtt = Some(s);
            }
            "credential" => {
                if !valid_credential_name(&s) {
                    return Err(err(
                        &here,
                        "must be a credential name (letters, digits, . _ -), not a value",
                    ));
                }
                n.credential = Some(s);
            }
            other => {
                return Err(err(
                    format!("{at}.{other}"),
                    "unknown key (known: url, mcp, mqtt, credential)",
                ));
            }
        }
    }
    Ok(n)
}

fn ssh(at: &str, v: &toml::Value) -> Result<SshDoor, ConfigError> {
    let t = table(at, v)?;
    let mut host = None;
    let mut port = 22u16;
    let mut user = DEFAULT_SSH_USER.to_owned();
    let mut runner = DEFAULT_RUNNER.to_owned();
    for (k, val) in t {
        match k.as_str() {
            "host" => {
                let h = text(at, k, val)?;
                if !valid_host(&h) {
                    return Err(err(
                        format!("{at}.host"),
                        "must be a host name or address (no leading -, spaces or @)",
                    ));
                }
                host = Some(h);
            }
            "port" => {
                port = val
                    .as_integer()
                    .and_then(|p| u16::try_from(p).ok())
                    .filter(|p| *p != 0)
                    .ok_or_else(|| err(format!("{at}.port"), "must be 1 to 65535"))?;
            }
            "user" => {
                let u = text(at, k, val)?;
                if !valid_user(&u) {
                    return Err(err(
                        format!("{at}.user"),
                        "must be a login name (lower-case letters, digits, _ -)",
                    ));
                }
                user = u;
            }
            "runner" => {
                let r = text(at, k, val)?;
                if !valid_runner_path(&r) {
                    return Err(err(
                        format!("{at}.runner"),
                        "must be an absolute path (letters, digits, / . _ -)",
                    ));
                }
                runner = r;
            }
            other => {
                return Err(err(
                    format!("{at}.{other}"),
                    "unknown key (known: host, port, user, runner)",
                ));
            }
        }
    }
    Ok(SshDoor {
        host: host.ok_or_else(|| err(format!("{at}.host"), "is required"))?,
        port,
        user,
        runner,
    })
}

/// Read the `[[device]]` sections of a `flynnos.toml` text. Other sections
/// of the file are not this crate's and are ignored. A file with no
/// `[[device]]` has no devices.
pub fn parse_devices(text_in: &str) -> Result<Vec<DeviceConfig>, ConfigError> {
    let doc: toml::Table = text_in
        .parse()
        .map_err(|e: toml::de::Error| err("flynnos.toml", e.message().to_string()))?;
    let Some(list) = doc.get("device") else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .ok_or_else(|| err("device", "must be an array of tables: [[device]]"))?;
    let mut out: Vec<DeviceConfig> = Vec::new();
    for (i, d) in list.iter().enumerate() {
        let at = format!("device[{i}]");
        let t = table(&at, d)?;
        let mut id = None;
        let mut plugin = None;
        let mut nat = None;
        let mut sshd = None;
        let mut settings = BTreeMap::new();
        for (k, v) in t {
            match k.as_str() {
                "id" => {
                    let s = text(&at, k, v)?;
                    if !valid_id(&s) {
                        return Err(err(
                            format!("{at}.id"),
                            "must be lower-case letters, digits and -, starting with a letter, up to 32 long",
                        ));
                    }
                    id = Some(s);
                }
                "plugin" => plugin = Some(text(&at, k, v)?),
                "native" => nat = Some(native(&format!("{at}.native"), v)?),
                "ssh" => sshd = Some(ssh(&format!("{at}.ssh"), v)?),
                other => {
                    let here = format!("{at}.{other}");
                    if !v.is_table() {
                        return Err(err(
                            here,
                            "unknown key (known: id, plugin, native, ssh, or a plugin's own table)",
                        ));
                    }
                    let j =
                        serde_json::to_value(v).map_err(|e| err(here.clone(), e.to_string()))?;
                    settings.insert(other.to_owned(), j);
                }
            }
        }
        let id = id.ok_or_else(|| err(format!("{at}.id"), "is required"))?;
        if out.iter().any(|o| o.id == id) {
            return Err(err(format!("{at}.id"), format!("{id:?} is used twice")));
        }
        out.push(DeviceConfig {
            id,
            plugin: plugin.ok_or_else(|| err(format!("{at}.plugin"), "is required"))?,
            native: nat,
            ssh: sshd,
            settings,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[other]
anything = 1

[[device]]
id = "ha"
plugin = "fake"
[device.native]
url = "http://ha.example:8123"
mcp = "/api/mcp"
credential = "ha.admin-token"
[device.ssh]
host = "ha.example"
[device.eg4]
manufacturers = ["EG4"]

[[device]]
id = "solar"
plugin = "fake"
[device.ssh]
host = "10.0.0.5"
port = 2222
"#;

    #[test]
    fn a_good_file_parses_and_other_sections_are_ignored() {
        let d = parse_devices(GOOD).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].id, "ha");
        let n = d[0].native.as_ref().unwrap();
        assert_eq!(n.credential.as_deref(), Some("ha.admin-token"));
        assert_eq!(d[0].ssh.as_ref().unwrap().port, 22);
        assert_eq!(d[0].ssh.as_ref().unwrap().user, "flynnos");
        assert_eq!(
            d[0].ssh.as_ref().unwrap().runner,
            "/usr/local/bin/flynnos-run"
        );
        assert_eq!(d[0].settings["eg4"]["manufacturers"][0], "EG4");
        assert_eq!(d[1].ssh.as_ref().unwrap().port, 2222);
        assert!(parse_devices("[x]\na=1").unwrap().is_empty());
    }

    fn bad(extra: &str) -> ConfigError {
        let text = format!("[[device]]\nid=\"a\"\nplugin=\"fake\"\n{extra}");
        parse_devices(&text).unwrap_err()
    }

    #[test]
    fn every_mistake_names_its_place() {
        assert_eq!(bad("typo = 1").at, "device[0].typo");
        assert_eq!(
            bad("[device.native]\nurll = \"x\"").at,
            "device[0].native.urll"
        );
        assert_eq!(
            bad("[device.ssh]\nhost = \"-oProxyCommand=x\"").at,
            "device[0].ssh.host"
        );
        assert_eq!(
            bad("[device.ssh]\nhost = \"a\"\nport = 0").at,
            "device[0].ssh.port"
        );
        assert_eq!(bad("[device.ssh]\nport = 22").at, "device[0].ssh.host");
        assert_eq!(
            bad("[device.ssh]\nhost = \"a\"\nuser = \"-x\"").at,
            "device[0].ssh.user"
        );
        assert_eq!(
            bad("[device.ssh]\nhost = \"a\"\nrunner = \"run.sh\"").at,
            "device[0].ssh.runner"
        );
        assert_eq!(
            bad("[device.ssh]\nhost = \"a\"\nrunner = \"/a/../b\"").at,
            "device[0].ssh.runner"
        );
        assert_eq!(
            bad("[device.native]\nurl = \"ftp://x\"").at,
            "device[0].native.url"
        );
        assert_eq!(
            bad("[device.native]\nmqtt = \"nohost\"").at,
            "device[0].native.mqtt"
        );
    }

    #[test]
    fn secrets_cannot_be_written_in_the_file() {
        // a password in the URL, a value where a name goes, an inline token
        assert!(
            bad("[device.native]\nurl = \"http://u:p@ha.example\"")
                .message
                .contains("user info")
        );
        assert!(
            bad("[device.native]\ncredential = \"abc def\"")
                .message
                .contains("name")
        );
        assert!(
            bad("[device.native]\ntoken = \"abc\"")
                .message
                .contains("unknown key")
        );
        assert!(bad("password = \"abc\"").message.contains("unknown key"));
    }

    #[test]
    fn ids_are_checked_and_unique() {
        let e = parse_devices("[[device]]\nid=\"Bad Id\"\nplugin=\"p\"").unwrap_err();
        assert_eq!(e.at, "device[0].id");
        let e =
            parse_devices("[[device]]\nid=\"a\"\nplugin=\"p\"\n[[device]]\nid=\"a\"\nplugin=\"p\"")
                .unwrap_err();
        assert!(e.message.contains("twice"));
        let e = parse_devices("[[device]]\nplugin=\"p\"").unwrap_err();
        assert_eq!(e.at, "device[0].id");
        assert!(parse_devices("device = 3").is_err());
        assert!(parse_devices("not toml [").is_err());
    }
}
