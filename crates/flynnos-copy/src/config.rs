//! `[copy]`: the settings of the nightly copy, read from `flynnos.toml`
//! (`[copy]`, with `[machine.NAME.copy]` laid over it). No secret value lives
//! here: the deploy key and the pinned known_hosts are named by path, and the
//! copy only ever passes those paths to `ssh`.
//!
//! Every key is optional. An unknown key is an error that names it.

use std::path::PathBuf;
use toml::{Table, Value};

/// What the copy does with the chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Render and compare with the repo; write nothing.
    Verify,
    /// Render, commit what changed and push it.
    Write,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "verify" => Some(Mode::Verify),
            "write" => Some(Mode::Write),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Verify => "verify",
            Mode::Write => "write",
        }
    }
}

/// What to do when an owned path was edited by hand since the last copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnHandEdit {
    /// Leave that path alone, write the others.
    SkipPath,
    /// Write nothing at all.
    Stop,
}

/// The `[copy]` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyConfig {
    pub mode: Mode,
    /// The copy's own working clone.
    pub repo_dir: PathBuf,
    /// Where it pushes. Write mode accepts only
    /// `git@github.com:<owner>/everything-app.git` (the ssh command ignores
    /// any ssh config, so an alias would not resolve).
    pub remote: String,
    pub branch: String,
    /// The public repo (F source), read-only, used by the importer.
    pub public_repo: String,
    /// Names of the two local doors (ssh host aliases).
    pub door_read: String,
    pub door_write: String,
    pub on_hand_edit: OnHandEdit,
    pub push_retries: u32,
    /// `m:<n>` once the switch happened, else empty.
    pub switch_marker: String,
    /// Where the lock, the state and `last.json` live.
    pub state_dir: PathBuf,
    /// The deploy key file (a path only; its bytes are never read here).
    pub deploy_key_path: Option<PathBuf>,
    /// The pinned known_hosts file (GitHub's host key only).
    pub known_hosts_path: Option<PathBuf>,
    /// The standing Sea ticket that gets a comment when a run fails (`FT-n`).
    pub sea_ticket: String,
    /// The remote MCP URL the rendered plugin's connector entry points at
    /// (`flynnos-copy plugin-render`, FT-173). Empty until set: nothing is
    /// hard-coded, and a render without it is refused.
    pub plugin_connector_url: String,
}

impl Default for CopyConfig {
    fn default() -> Self {
        CopyConfig {
            mode: Mode::Verify,
            repo_dir: PathBuf::from("/var/lib/flynnos-copy/everything-app"),
            remote: "git@github.com:PlotNode-Field-Robotics/everything-app.git".into(),
            branch: "main".into(),
            public_repo: "https://github.com/PlotNode-Field-Robotics/flynnos.git".into(),
            door_read: "flynnos-copy-ro".into(),
            door_write: "flynnos-copy-rw".into(),
            on_hand_edit: OnHandEdit::SkipPath,
            push_retries: 3,
            switch_marker: String::new(),
            state_dir: PathBuf::from("/var/lib/flynnos-copy"),
            deploy_key_path: None,
            known_hosts_path: None,
            sea_ticket: String::new(),
            plugin_connector_url: String::new(),
        }
    }
}

/// Every key with its type and default, for the GEM page and the help.
pub const KEYS: &[(&str, &str)] = &[
    ("mode", "verify or write, default verify"),
    (
        "repo_dir",
        "absolute path, default /var/lib/flynnos-copy/everything-app: the copy's own working clone",
    ),
    (
        "remote",
        "where the copy pushes, default git@github.com:PlotNode-Field-Robotics/everything-app.git; write mode accepts only git@github.com:<owner>/everything-app.git",
    ),
    ("branch", "branch name, default main"),
    (
        "public_repo",
        "URL of the public repo (the F series source, read-only), default the FlynnOS repo",
    ),
    (
        "door_read",
        "name of the read-only door alias, default flynnos-copy-ro",
    ),
    (
        "door_write",
        "name of the door alias used for the failure comment, default flynnos-copy-rw",
    ),
    (
        "on_hand_edit",
        "skip_path or stop, default skip_path: what to do with a hand-edited owned path",
    ),
    ("push_retries", "1 to 10, default 3"),
    (
        "switch_marker",
        "m:<number> set once at the switch, default empty",
    ),
    (
        "state_dir",
        "absolute path, default /var/lib/flynnos-copy: the lock, the state and last.json",
    ),
    (
        "deploy_key_path",
        "absolute path of the deploy key file (the path only, never the key)",
    ),
    (
        "known_hosts_path",
        "absolute path of the pinned known_hosts file",
    ),
    (
        "sea_ticket",
        "FT-<number> of the standing ticket that gets a comment when a run fails",
    ),
    (
        "plugin_connector_url",
        "https URL of the remote MCP endpoint the rendered plugin's connector points at, default empty (plugin-render refuses until it is set)",
    ),
];

/// Why a `[copy]` section was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// A key this section does not have.
    Unknown(String),
    /// A key with a value that does not fit.
    Invalid { key: String, want: String },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Unknown(k) => write!(f, "unknown key `copy.{k}`"),
            ConfigError::Invalid { key, want } => write!(f, "`copy.{key}` must be {want}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl ConfigError {
    /// The key the error is about.
    pub fn key(&self) -> &str {
        match self {
            ConfigError::Unknown(k) => k,
            ConfigError::Invalid { key, .. } => key,
        }
    }
}

fn bad(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: key.into(),
        want: want.into(),
    }
}

/// Characters a path or a name may use where it ends up inside a git or ssh
/// command line (`GIT_SSH_COMMAND` is split by a shell, so nothing else).
pub fn plain_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 400
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | '@'))
        && !s.contains("..")
}

fn abs_path(key: &str, s: &str) -> Result<PathBuf, ConfigError> {
    if s.starts_with('/') && plain_path(s) {
        Ok(PathBuf::from(s))
    } else {
        Err(bad(
            key,
            "an absolute path of letters, digits and . _ - + @ /",
        ))
    }
}

/// A branch name git accepts, and one that cannot be read as an option.
pub fn valid_branch(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with(['-', '/', '.'])
        && !s.ends_with(['/', '.'])
        && !s.contains("..")
        && !s.contains("//")
        && !s.ends_with(".lock")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
}

fn valid_remote(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 300
        && !s.starts_with('-')
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':' | '@' | '+' | '~')
        })
}

fn alias(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn switch_marker_ok(s: &str) -> bool {
    s.is_empty()
        || s.strip_prefix("m:").is_some_and(|n| {
            !n.is_empty() && n.len() <= 18 && n.bytes().all(|b| b.is_ascii_digit())
        })
}

fn ticket_ok(s: &str) -> bool {
    s.is_empty()
        || s.strip_prefix("FT-").is_some_and(|n| {
            !n.is_empty() && n.len() <= 12 && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// An `https://` URL for a connector entry: a plain host (letters, digits,
/// `.` and `-`), an optional port, an optional path of plain characters; no
/// user info, query or fragment.
pub fn connector_url_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    if s.len() > 300 {
        return false;
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host_ok = !host.is_empty()
        && host.split('.').all(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    let port_ok =
        port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    let path_ok = path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
        && !path.contains("..")
        && !path.contains("//");
    host_ok && port_ok && path_ok
}

/// Check and read a `[copy]` table.
pub fn parse(t: &Table) -> Result<CopyConfig, ConfigError> {
    let mut c = CopyConfig::default();
    for (k, v) in t {
        let s = || v.as_str().ok_or_else(|| bad(k, "text"));
        match k.as_str() {
            "mode" => c.mode = Mode::parse(s()?).ok_or_else(|| bad(k, "verify or write"))?,
            "repo_dir" => c.repo_dir = abs_path(k, s()?)?,
            "state_dir" => c.state_dir = abs_path(k, s()?)?,
            "deploy_key_path" => c.deploy_key_path = Some(abs_path(k, s()?)?),
            "known_hosts_path" => c.known_hosts_path = Some(abs_path(k, s()?)?),
            "remote" => {
                let r = s()?;
                if !valid_remote(r) {
                    return Err(bad(k, "a host alias with a repo, a URL or a path"));
                }
                c.remote = r.into();
            }
            "public_repo" => {
                let r = s()?;
                if !valid_remote(r) {
                    return Err(bad(k, "a URL or a path"));
                }
                c.public_repo = r.into();
            }
            "branch" => {
                let b = s()?;
                if !valid_branch(b) {
                    return Err(bad(k, "a plain branch name"));
                }
                c.branch = b.into();
            }
            "door_read" | "door_write" => {
                let a = s()?;
                if !alias(a) {
                    return Err(bad(k, "a name of letters, digits and . _ -"));
                }
                if k == "door_read" {
                    c.door_read = a.into();
                } else {
                    c.door_write = a.into();
                }
            }
            "on_hand_edit" => {
                c.on_hand_edit = match s()? {
                    "skip_path" => OnHandEdit::SkipPath,
                    "stop" => OnHandEdit::Stop,
                    _ => return Err(bad(k, "skip_path or stop")),
                }
            }
            "push_retries" => {
                c.push_retries = match v {
                    Value::Integer(n) if (1..=10).contains(n) => *n as u32,
                    _ => return Err(bad(k, "a whole number from 1 to 10")),
                }
            }
            "switch_marker" => {
                let m = s()?;
                if !switch_marker_ok(m) {
                    return Err(bad(k, "empty or m:<number>"));
                }
                c.switch_marker = m.into();
            }
            "sea_ticket" => {
                let tk = s()?;
                if !ticket_ok(tk) {
                    return Err(bad(k, "empty or FT-<number>"));
                }
                c.sea_ticket = tk.into();
            }
            "plugin_connector_url" => {
                let u = s()?;
                if !u.is_empty() && !connector_url_ok(u) {
                    return Err(bad(
                        k,
                        "empty or an https URL (plain host, optional port and path, no query)",
                    ));
                }
                c.plugin_connector_url = u.into();
            }
            _ => return Err(ConfigError::Unknown(k.clone())),
        }
    }
    Ok(c)
}

/// Read `[copy]` out of a whole `flynnos.toml`, with `[machine.NAME.copy]`
/// laid over it when `machine` is given. A file with no `[copy]` gives the
/// defaults.
pub fn from_flynnos_toml(text: &str, machine: Option<&str>) -> Result<CopyConfig, String> {
    let root: Table = text
        .parse()
        .map_err(|_| "the config file is not valid TOML".to_string())?;
    let mut merged = match root.get("copy") {
        Some(Value::Table(t)) => t.clone(),
        Some(_) => return Err("`copy` must be a table".into()),
        None => Table::new(),
    };
    if let Some(m) = machine
        && let Some(Value::Table(ms)) = root.get("machine")
        && let Some(Value::Table(one)) = ms.get(m)
        && let Some(Value::Table(over)) = one.get("copy")
    {
        for (k, v) in over {
            merged.insert(k.clone(), v.clone());
        }
    }
    parse(&merged).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Table {
        s.parse().unwrap()
    }

    #[test]
    fn defaults_are_the_specs() {
        let c = parse(&Table::new()).unwrap();
        assert_eq!(c.mode, Mode::Verify);
        assert_eq!(c.push_retries, 3);
        assert_eq!(c.on_hand_edit, OnHandEdit::SkipPath);
        assert_eq!(c.branch, "main");
        assert_eq!(c.switch_marker, "");
    }

    #[test]
    fn every_listed_key_is_read_and_unknown_keys_are_refused() {
        for (k, _) in KEYS {
            // a float is never valid, so a known key fails as invalid
            let e = parse(&t(&format!("{k} = 0.5"))).unwrap_err();
            assert!(matches!(e, ConfigError::Invalid { .. }), "{k}: {e}");
        }
        assert_eq!(
            parse(&t("nope = 1")).unwrap_err(),
            ConfigError::Unknown("nope".into())
        );
    }

    #[test]
    fn values_that_could_reach_a_command_line_are_refused() {
        for bad in [
            "branch = \"-x\"",
            "branch = \"a b\"",
            "branch = \"a..b\"",
            "remote = \"--upload-pack=x\"",
            "remote = \"a b\"",
            "repo_dir = \"rel/path\"",
            "deploy_key_path = \"/k ey\"",
            "deploy_key_path = \"/k;rm\"",
            "known_hosts_path = \"/a/../b\"",
            "switch_marker = \"7\"",
            "sea_ticket = \"x\"",
            "mode = \"push\"",
            "push_retries = 0",
            "push_retries = 11",
        ] {
            assert!(parse(&t(bad)).is_err(), "{bad}");
        }
        assert!(
            parse(&t(
                "deploy_key_path = \"/var/lib/flynnos-copy/keys/everything-app\"\nswitch_marker = \"m:120\"\nsea_ticket = \"FT-9\"\nmode = \"write\""
            ))
            .is_ok()
        );
    }

    #[test]
    fn the_plugin_connector_url_is_checked_and_never_defaulted() {
        assert_eq!(parse(&Table::new()).unwrap().plugin_connector_url, "");
        for ok in [
            "https://mcp.example.test",
            "https://mcp.example.test/",
            "https://mcp.example.test:8443/mcp",
        ] {
            let c = parse(&t(&format!("plugin_connector_url = \"{ok}\""))).unwrap();
            assert_eq!(c.plugin_connector_url, ok);
        }
        for bad in [
            "http://mcp.example.test",
            "https://",
            "https://user@mcp.example.test",
            "https://mcp.example.test/?a=b",
            "https://mcp.example.test/#x",
            "https://mcp.example.test/../x",
            "https://mcp.example.test:port",
            "https://-a.example.test",
            "https://a b.example.test",
            "mcp.example.test",
        ] {
            assert!(
                parse(&t(&format!("plugin_connector_url = \"{bad}\""))).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_machine_section_is_laid_over_the_base() {
        let text = "schema = 1\n[copy]\nmode = \"verify\"\npush_retries = 2\n[machine.arcade.copy]\nmode = \"write\"\n";
        let c = from_flynnos_toml(text, Some("arcade")).unwrap();
        assert_eq!((c.mode, c.push_retries), (Mode::Write, 2));
        let c = from_flynnos_toml(text, Some("mac")).unwrap();
        assert_eq!(c.mode, Mode::Verify);
        assert_eq!(
            from_flynnos_toml("schema = 1", None).unwrap(),
            CopyConfig::default()
        );
    }
}
