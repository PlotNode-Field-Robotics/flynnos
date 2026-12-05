//! Data, config and log directories per OS, with overrides.
//!
//! | OS | data | config | logs |
//! |---|---|---|---|
//! | macOS | `~/Library/Application Support/FlynnOS/data` | `~/Library/Application Support/FlynnOS` | `~/Library/Logs/FlynnOS` |
//! | Linux, root (the system service) | `/var/lib/flynnos` | `/etc/flynnos` | `/var/log/flynnos` |
//! | Linux, other users | `$XDG_DATA_HOME/flynnos` | `$XDG_CONFIG_HOME/flynnos` | `$XDG_STATE_HOME/flynnos/log` |
//!
//! (XDG defaults: `~/.local/share`, `~/.config`, `~/.local/state`.)
//!
//! Each directory can be overridden: an explicit value (a command-line flag)
//! beats the environment (`FLYNNOS_DATA_DIR`, `FLYNNOS_CONFIG_DIR`,
//! `FLYNNOS_LOG_DIR`), which beats the OS default.

use std::fmt;
use std::path::{Path, PathBuf};

/// The operating systems FlynnOS supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Linux,
}

impl Os {
    /// The OS this binary was built for.
    pub fn current() -> Result<Os, PathError> {
        if cfg!(target_os = "macos") {
            Ok(Os::MacOs)
        } else if cfg!(target_os = "linux") {
            Ok(Os::Linux)
        } else {
            Err(PathError::UnsupportedOs)
        }
    }
}

/// A view of the environment, so tests can supply a fake one.
pub struct Env<'a> {
    /// Look up an environment variable. Empty values count as unset.
    pub var: &'a dyn Fn(&str) -> Option<String>,
    /// The home directory of the current user.
    pub home: Option<PathBuf>,
    /// Whether the process runs as root (decides system vs user paths on Linux).
    pub is_root: bool,
}

impl Env<'_> {
    fn get(&self, key: &str) -> Option<String> {
        (self.var)(key).filter(|v| !v.is_empty())
    }
}

/// Explicit overrides (from command-line flags). Each beats the environment.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    pub data: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub log: Option<PathBuf>,
}

/// The three directories FlynnOS uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dirs {
    /// Everything that matters: the DISC file store. Copy this to move.
    pub data: PathBuf,
    /// `flynnosd.toml` lives here. Machine specific, not part of the data.
    pub config: PathBuf,
    /// Log files (when logging to files rather than the service manager's journal).
    pub log: PathBuf,
}

/// Why the directories could not be worked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    UnsupportedOs,
    /// No home directory known and no override for a directory that needs it.
    NoHome,
    /// An override or environment value that is not an absolute path.
    NotAbsolute(String),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::UnsupportedOs => write!(f, "this operating system is not supported"),
            PathError::NoHome => write!(
                f,
                "cannot find the home directory; set FLYNNOS_DATA_DIR, FLYNNOS_CONFIG_DIR and FLYNNOS_LOG_DIR"
            ),
            PathError::NotAbsolute(p) => write!(f, "directory must be an absolute path: {p}"),
        }
    }
}

impl std::error::Error for PathError {}

fn absolute(p: PathBuf) -> Result<PathBuf, PathError> {
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(PathError::NotAbsolute(p.display().to_string()))
    }
}

/// Work out the directories for `os`. Pure: reads only `env` and `overrides`.
pub fn resolve(os: Os, env: &Env<'_>, overrides: &Overrides) -> Result<Dirs, PathError> {
    let explicit = |o: &Option<PathBuf>, key: &str| -> Result<Option<PathBuf>, PathError> {
        match o {
            Some(p) => absolute(p.clone()).map(Some),
            None => env.get(key).map(|v| absolute(PathBuf::from(v))).transpose(),
        }
    };
    let data = explicit(&overrides.data, "FLYNNOS_DATA_DIR")?;
    let config = explicit(&overrides.config, "FLYNNOS_CONFIG_DIR")?;
    let log = explicit(&overrides.log, "FLYNNOS_LOG_DIR")?;
    let (d, c, l) = if data.is_some() && config.is_some() && log.is_some() {
        // Fully overridden: no defaults (and so no home directory) needed.
        (PathBuf::new(), PathBuf::new(), PathBuf::new())
    } else {
        defaults(os, env)?
    };
    Ok(Dirs {
        data: data.unwrap_or(d),
        config: config.unwrap_or(c),
        log: log.unwrap_or(l),
    })
}

fn defaults(os: Os, env: &Env<'_>) -> Result<(PathBuf, PathBuf, PathBuf), PathError> {
    match os {
        Os::MacOs => {
            let home = env.home.clone().ok_or(PathError::NoHome)?;
            let base = home.join("Library/Application Support/FlynnOS");
            Ok((
                base.join("data"),
                base.clone(),
                home.join("Library/Logs/FlynnOS"),
            ))
        }
        Os::Linux if env.is_root => Ok((
            PathBuf::from("/var/lib/flynnos"),
            PathBuf::from("/etc/flynnos"),
            PathBuf::from("/var/log/flynnos"),
        )),
        Os::Linux => {
            let xdg = |key: &str, fallback: &str| -> Result<PathBuf, PathError> {
                match env.get(key) {
                    Some(v) => absolute(PathBuf::from(v)),
                    None => Ok(env.home.clone().ok_or(PathError::NoHome)?.join(fallback)),
                }
            };
            Ok((
                xdg("XDG_DATA_HOME", ".local/share")?.join("flynnos"),
                xdg("XDG_CONFIG_HOME", ".config")?.join("flynnos"),
                xdg("XDG_STATE_HOME", ".local/state")?.join("flynnos/log"),
            ))
        }
    }
}

/// The directories for this process on this OS, from the real environment.
pub fn current(overrides: &Overrides) -> Result<Dirs, PathError> {
    let os = Os::current()?;
    let var = |k: &str| std::env::var(k).ok();
    let env = Env {
        var: &var,
        home: std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from),
        is_root: running_as_root(),
    };
    resolve(os, &env, overrides)
}

/// On Linux the owner of `/proc/self` is the
/// process's effective user; on macOS the user service is never root.
/// Whether this process is root (see below).
pub fn running_as_root() -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// When running as root, give `target` the owner and group of `reference`
/// (the data dir), so files root creates stay usable by the service account.
pub fn match_owner(reference: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if !running_as_root() {
        return Ok(());
    }
    let m = std::fs::metadata(reference)?;
    std::os::unix::fs::chown(target, Some(m.uid()), Some(m.gid()))
}

/// [`match_owner`] for a whole tree (the target and everything below it).
pub fn match_owner_recursive(reference: &Path, target: &Path) -> std::io::Result<()> {
    match_owner(reference, target)?;
    if std::fs::symlink_metadata(target)?.is_dir() {
        for e in std::fs::read_dir(target)? {
            match_owner_recursive(reference, &e?.path())?;
        }
    }
    Ok(())
}

/// The config file inside a config directory.
pub fn config_file(config_dir: &Path) -> PathBuf {
    config_dir.join("flynnosd.toml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn dirs(
        os: Os,
        vars: &[(&str, &str)],
        home: Option<&str>,
        root: bool,
        o: &Overrides,
    ) -> Result<Dirs, PathError> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let var = move |k: &str| map.get(k).cloned();
        let env = Env {
            var: &var,
            home: home.map(PathBuf::from),
            is_root: root,
        };
        resolve(os, &env, o)
    }

    #[test]
    fn macos_defaults() {
        let d = dirs(
            Os::MacOs,
            &[],
            Some("/Users/test"),
            false,
            &Overrides::default(),
        )
        .unwrap();
        assert_eq!(
            d.data,
            PathBuf::from("/Users/test/Library/Application Support/FlynnOS/data")
        );
        assert_eq!(
            d.config,
            PathBuf::from("/Users/test/Library/Application Support/FlynnOS")
        );
        assert_eq!(d.log, PathBuf::from("/Users/test/Library/Logs/FlynnOS"));
    }

    #[test]
    fn linux_root_uses_system_paths_even_without_home() {
        let d = dirs(Os::Linux, &[], None, true, &Overrides::default()).unwrap();
        assert_eq!(d.data, PathBuf::from("/var/lib/flynnos"));
        assert_eq!(d.config, PathBuf::from("/etc/flynnos"));
        assert_eq!(d.log, PathBuf::from("/var/log/flynnos"));
    }

    #[test]
    fn linux_user_uses_xdg_with_fallbacks() {
        let d = dirs(
            Os::Linux,
            &[],
            Some("/home/t"),
            false,
            &Overrides::default(),
        )
        .unwrap();
        assert_eq!(d.data, PathBuf::from("/home/t/.local/share/flynnos"));
        assert_eq!(d.config, PathBuf::from("/home/t/.config/flynnos"));
        assert_eq!(d.log, PathBuf::from("/home/t/.local/state/flynnos/log"));
        let d = dirs(
            Os::Linux,
            &[
                ("XDG_DATA_HOME", "/x/data"),
                ("XDG_CONFIG_HOME", "/x/cfg"),
                ("XDG_STATE_HOME", "/x/state"),
            ],
            Some("/home/t"),
            false,
            &Overrides::default(),
        )
        .unwrap();
        assert_eq!(d.data, PathBuf::from("/x/data/flynnos"));
        assert_eq!(d.config, PathBuf::from("/x/cfg/flynnos"));
        assert_eq!(d.log, PathBuf::from("/x/state/flynnos/log"));
    }

    #[test]
    fn explicit_beats_env_beats_default() {
        let o = Overrides {
            data: Some(PathBuf::from("/flag/data")),
            ..Overrides::default()
        };
        let d = dirs(
            Os::Linux,
            &[
                ("FLYNNOS_DATA_DIR", "/env/data"),
                ("FLYNNOS_CONFIG_DIR", "/env/cfg"),
            ],
            Some("/home/t"),
            false,
            &o,
        )
        .unwrap();
        assert_eq!(d.data, PathBuf::from("/flag/data"));
        assert_eq!(d.config, PathBuf::from("/env/cfg"));
        assert_eq!(d.log, PathBuf::from("/home/t/.local/state/flynnos/log"));
    }

    #[test]
    fn full_override_needs_no_home() {
        let d = dirs(
            Os::MacOs,
            &[
                ("FLYNNOS_DATA_DIR", "/a"),
                ("FLYNNOS_CONFIG_DIR", "/b"),
                ("FLYNNOS_LOG_DIR", "/c"),
            ],
            None,
            false,
            &Overrides::default(),
        )
        .unwrap();
        assert_eq!(
            (d.data, d.config, d.log),
            (
                PathBuf::from("/a"),
                PathBuf::from("/b"),
                PathBuf::from("/c")
            )
        );
    }

    #[test]
    fn missing_home_and_relative_paths_are_errors() {
        assert_eq!(
            dirs(Os::MacOs, &[], None, false, &Overrides::default()),
            Err(PathError::NoHome)
        );
        assert_eq!(
            dirs(
                Os::Linux,
                &[("FLYNNOS_DATA_DIR", "rel/dir")],
                Some("/h"),
                false,
                &Overrides::default()
            ),
            Err(PathError::NotAbsolute("rel/dir".into()))
        );
        // Empty env values count as unset.
        let d = dirs(
            Os::Linux,
            &[("FLYNNOS_DATA_DIR", "")],
            Some("/h"),
            false,
            &Overrides::default(),
        )
        .unwrap();
        assert_eq!(d.data, PathBuf::from("/h/.local/share/flynnos"));
    }

    #[test]
    fn config_file_name() {
        assert_eq!(
            config_file(Path::new("/etc/flynnos")),
            PathBuf::from("/etc/flynnos/flynnosd.toml")
        );
    }
}
