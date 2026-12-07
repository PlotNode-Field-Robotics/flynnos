//! The connector entry in `flynnos.toml` (F-017): how PORTAL reaches FlynnOS.
//!
//! ```toml
//! [connectors.arcade]
//! transport = "ssh"                 # "ssh" (default) or "command"
//! host = "flynnos@ARCADE-HOST"     # ssh destination: user@host or an alias
//! identity = "~/.ssh/flynnos-portal"   # optional key FILE name, never a secret
//! ssh_args = ["-p", "2222"]         # optional extra ssh arguments
//!
//! [portal.terminal]                 # M-7: the pop-up terminal (own ssh user)
//! host = "arcade"                   # a Host from the owner's ~/.ssh/config
//! ```
//!
//! Only these tables are read here; the rest of the file belongs to other
//! parts of FlynnOS. Inside these tables an unknown key is an error (F-017
//! #3: a typo must not silently do nothing). Secrets stay out of the file
//! (F-017 #6): `identity` names a key file, ssh reads it.

use std::path::{Path, PathBuf};

pub use crate::gem::{CONNECTOR_KEYS, TERMINAL_KEYS};

/// How the MCP child process is started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

/// The ARCADE connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connector {
    /// What the load screen and top bar call it.
    pub name: String,
    pub spawn: CommandSpec,
    /// What the boot line shows (`ssh flynnos@ARCADE-HOST`).
    pub label: String,
}

/// The pop-up terminal's target (M-7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalConfig {
    /// Passed to `ssh` as is: the owner's own ssh config does the rest.
    pub host: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveConfig {
    pub arcade: Option<Connector>,
    pub terminal: Option<TerminalConfig>,
    /// The folder the config file is in: PORTAL keeps its own small files
    /// there (the GEM favourites).
    pub dir: Option<PathBuf>,
}

/// Where the config file lives: `$FLYNNOS_CONFIG`, else
/// `$XDG_CONFIG_HOME/flynnos/flynnos.toml`, else `~/.config/flynnos/flynnos.toml`
/// (the same on macOS: one file for every machine, F-017).
pub fn default_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("FLYNNOS_CONFIG").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(x).join("flynnos/flynnos.toml"));
    }
    let home = std::env::var_os("HOME").filter(|p| !p.is_empty())?;
    Some(PathBuf::from(home).join(".config/flynnos/flynnos.toml"))
}

/// The file PORTAL reads: the `portal.toml` that `flynnos apply` generated
/// beside `flynnos.toml` when there is one (it has this machine's overrides
/// merged in), else `flynnos.toml` itself.
pub fn portal_path() -> Option<PathBuf> {
    default_path().map(prefer_generated)
}

fn prefer_generated(master: PathBuf) -> PathBuf {
    let generated = master.with_file_name("portal.toml");
    if generated.is_file() {
        generated
    } else {
        master
    }
}

/// Reads the file. A missing file is an empty config, not an error: PORTAL
/// then says on the load screen that no connector is set.
pub fn load(path: &Path) -> Result<LiveConfig, String> {
    let dir = path.parent().map(Path::to_path_buf);
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text, home().as_deref()).map(|c| LiveConfig { dir, ..c }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LiveConfig {
            dir,
            ..LiveConfig::default()
        }),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn home() -> Option<String> {
    std::env::var("HOME").ok().filter(|h| !h.is_empty())
}

/// Parses the text; `home` expands a leading `~/` in `identity`.
pub fn parse(text: &str, home: Option<&str>) -> Result<LiveConfig, String> {
    let root: toml::Table = text.parse().map_err(|e| format!("flynnos.toml: {e}"))?;
    let mut cfg = LiveConfig::default();
    if let Some(conns) = root.get("connectors") {
        let conns = table(conns, "connectors")?;
        if let Some(a) = conns.get("arcade") {
            cfg.arcade = Some(connector(table(a, "connectors.arcade")?, home)?);
        }
    }
    if let Some(p) = root.get("portal") {
        let p = table(p, "portal")?;
        if let Some(t) = p.get("terminal") {
            let t = table(t, "portal.terminal")?;
            keys(t, TERMINAL_KEYS, "portal.terminal")?;
            cfg.terminal = Some(TerminalConfig {
                host: host_of(t, "portal.terminal")?,
            });
        }
    }
    Ok(cfg)
}

fn table<'a>(v: &'a toml::Value, name: &str) -> Result<&'a toml::Table, String> {
    v.as_table()
        .ok_or_else(|| format!("flynnos.toml: [{name}] must be a table"))
}

fn keys(t: &toml::Table, allowed: &[(&str, &str)], name: &str) -> Result<(), String> {
    match t.keys().find(|k| !allowed.iter().any(|(a, _)| a == k)) {
        Some(k) => Err(format!(
            "flynnos.toml: unknown key `{k}` in [{name}] (known: {})",
            allowed
                .iter()
                .map(|(a, _)| *a)
                .collect::<Vec<_>>()
                .join(", ")
        )),
        None => Ok(()),
    }
}

fn string(t: &toml::Table, key: &str, name: &str) -> Result<Option<String>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
        Some(_) => Err(format!(
            "flynnos.toml: `{key}` in [{name}] must be a non-empty string"
        )),
    }
}

fn host_of(t: &toml::Table, name: &str) -> Result<String, String> {
    let h =
        string(t, "host", name)?.ok_or_else(|| format!("flynnos.toml: [{name}] needs `host`"))?;
    check_host(&h).map_err(|e| format!("flynnos.toml: `host` in [{name}] {e}"))?;
    Ok(h)
}

/// Is `h` a host ssh can take as its destination? A host that starts with
/// `-` would be read by ssh as an option. Used for every ssh command PORTAL
/// builds, so a bad host is refused wherever it came from.
pub fn check_host(h: &str) -> Result<(), String> {
    if h.is_empty() || h.starts_with('-') || h.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("must be a user@host or an ssh alias".into());
    }
    Ok(())
}

fn list(t: &toml::Table, key: &str, name: &str) -> Result<Vec<String>, String> {
    match t.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_str().map(str::to_owned).ok_or_else(|| {
                    format!("flynnos.toml: `{key}` in [{name}] must be a list of strings")
                })
            })
            .collect(),
        Some(_) => Err(format!(
            "flynnos.toml: `{key}` in [{name}] must be a list of strings"
        )),
    }
}

fn connector(t: &toml::Table, home: Option<&str>) -> Result<Connector, String> {
    let name = "connectors.arcade";
    keys(t, CONNECTOR_KEYS, name)?;
    let transport = string(t, "transport", name)?.unwrap_or_else(|| "ssh".into());
    match transport.as_str() {
        "ssh" => {
            for k in ["program", "args"] {
                if t.contains_key(k) {
                    return Err(format!(
                        "flynnos.toml: `{k}` in [{name}] is for transport = \"command\""
                    ));
                }
            }
            let host = host_of(t, name)?;
            let mut args: Vec<String> = [
                // No pty (stdio carries JSON lines), no prompts (keys only,
                // F-029), and a dead link is noticed in under a minute.
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=8",
                "-o",
                "ServerAliveInterval=10",
                "-o",
                "ServerAliveCountMax=3",
                // no port, agent or X11 forwarding from a config line or a
                // `Host` block: this link carries MCP and nothing else
                "-o",
                "ClearAllForwardings=yes",
            ]
            .map(String::from)
            .to_vec();
            if let Some(id) = string(t, "identity", name)? {
                let id = match (id.strip_prefix("~/"), home) {
                    (Some(rest), Some(h)) => format!("{h}/{rest}"),
                    _ => id,
                };
                args.extend(["-i".into(), id, "-o".into(), "IdentitiesOnly=yes".into()]);
            }
            args.extend(list(t, "ssh_args", name)?);
            // `--`: whatever the host is, ssh reads it as the destination
            args.push("--".into());
            args.push(host.clone());
            Ok(Connector {
                name: "arcade".into(),
                spawn: CommandSpec {
                    program: "ssh".into(),
                    args,
                },
                label: format!("ssh {host}"),
            })
        }
        "command" => {
            for k in ["host", "identity", "ssh_args"] {
                if t.contains_key(k) {
                    return Err(format!(
                        "flynnos.toml: `{k}` in [{name}] is for transport = \"ssh\""
                    ));
                }
            }
            let program = string(t, "program", name)?.ok_or_else(|| {
                format!("flynnos.toml: [{name}] needs `program` with transport = \"command\"")
            })?;
            let args = list(t, "args", name)?;
            Ok(Connector {
                name: "arcade".into(),
                label: program.clone(),
                spawn: CommandSpec { program, args },
            })
        }
        other => Err(format!(
            "flynnos.toml: `transport` in [{name}] is \"ssh\" or \"command\", not \"{other}\""
        )),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_generated_portal_toml_beside_the_file_wins() {
        let d = std::env::temp_dir().join(format!("portal-live-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let master = d.join("flynnos.toml");
        assert_eq!(prefer_generated(master.clone()), master);
        std::fs::write(d.join("portal.toml"), "").unwrap();
        assert_eq!(prefer_generated(master), d.join("portal.toml"));
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;

    #[test]
    fn ssh_default_and_identity() {
        let c = parse(
            "[connectors.arcade]\nhost = \"flynnos@ARCADE-HOST\"\nidentity = \"~/.ssh/k\"\nssh_args = [\"-p\", \"2222\"]\n",
            Some("/home/x"),
        )
        .unwrap();
        let a = c.arcade.unwrap();
        assert_eq!(a.spawn.program, "ssh");
        assert_eq!(a.label, "ssh flynnos@ARCADE-HOST");
        let n = a.spawn.args.len();
        assert_eq!(a.spawn.args[n - 2], "--");
        assert_eq!(a.spawn.args[n - 1], "flynnos@ARCADE-HOST");
        assert!(a.spawn.args.join(" ").contains("ClearAllForwardings=yes"));
        let s = a.spawn.args.join(" ");
        assert!(s.contains("-i /home/x/.ssh/k -o IdentitiesOnly=yes"), "{s}");
        assert!(s.contains("BatchMode=yes") && s.contains("-p 2222"), "{s}");
    }

    #[test]
    fn empty_and_other_tables_are_fine() {
        assert_eq!(parse("", None).unwrap(), LiveConfig::default());
        assert_eq!(
            parse("[theme]\nname = \"x\"\n", None).unwrap(),
            LiveConfig::default()
        );
    }

    #[test]
    fn typos_and_bad_values_are_errors() {
        for (text, want) in [
            ("[connectors.arcade]\nhots = \"a\"\n", "unknown key `hots`"),
            ("[connectors.arcade]\n", "needs `host`"),
            (
                "[connectors.arcade]\nhost = \"-oProxyCommand=x\"\n",
                "must be a user@host",
            ),
            (
                "[connectors.arcade]\nhost = \"a\"\ntransport = \"tcp\"\n",
                "not \"tcp\"",
            ),
            (
                "[connectors.arcade]\ntransport = \"command\"\n",
                "needs `program`",
            ),
            (
                "[connectors.arcade]\nhost = \"a\"\nprogram = \"x\"\n",
                "is for transport",
            ),
            (
                "[portal.terminal]\nhost = \"a\"\nshell = \"b\"\n",
                "unknown key `shell`",
            ),
            ("connectors = 3\n", "must be a table"),
            ("[connectors\n", "flynnos.toml:"),
        ] {
            let e = parse(text, None).unwrap_err();
            assert!(e.contains(want), "{text:?}: {e}");
        }
    }

    #[test]
    fn command_transport_and_terminal() {
        let c = parse(
            "[connectors.arcade]\ntransport = \"command\"\nprogram = \"flynnos-mcp\"\nargs = [\"--agent\", \"portal\"]\n[portal.terminal]\nhost = \"arcade\"\n",
            None,
        )
        .unwrap();
        assert_eq!(c.arcade.unwrap().spawn.args, ["--agent", "portal"]);
        assert_eq!(c.terminal.unwrap().host, "arcade");
    }

    #[test]
    fn missing_file_is_empty() {
        let p = std::env::temp_dir().join("portal-live-no-such-dir/flynnos.toml");
        let c = load(&p).unwrap();
        // only the directory (for local files such as favourites) is set
        assert_eq!(c.dir.as_deref(), p.parent());
        assert_eq!(LiveConfig { dir: None, ..c }, LiveConfig::default());
    }
}
