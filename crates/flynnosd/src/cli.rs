//! Command-line parsing. Hand written: the interface is six words and four flags.

use flynnos_platform::Overrides;
use std::path::PathBuf;

pub const USAGE: &str = "\
flynnosd: the FlynnOS service

usage: flynnosd [flags] <command>

commands:
  run                 run the service in the foreground (what launchd/systemd start)
  install             install and start the service (launchd user agent on macOS,
                      hardened systemd unit on Linux; the latter needs root)
  uninstall           stop and remove the service (data and config are kept)
  status              service manager state plus the health endpoint; exit 3 if not running
  export <file>       copy the data dir into one verified archive (service must be stopped)
  import <file>       verify an archive and unpack it into an empty data dir
  paths               print the config file and the data, config and log dirs
  version | help

flags:
  --config <file>     config file (default: <config dir>/flynnosd.toml; env FLYNNOS_CONFIG)
  --data-dir <dir>    data dir (env FLYNNOS_DATA_DIR; beats the config file)
  --log-dir <dir>     log dir (env FLYNNOS_LOG_DIR)
  --config-dir <dir>  config dir (env FLYNNOS_CONFIG_DIR)

install flags:   --user <name> (Linux service account, default flynnos), --no-start
import flags:    --sha256 <hex> (refuse unless the archive digest matches)

Moving Mac to ARCADE: `flynnosd export f.flynnosx` on the Mac, copy f.flynnosx
over, `flynnosd import f.flynnosx` and `sudo flynnosd install` on ARCADE.
";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run,
    Install {
        user: Option<String>,
        start: bool,
    },
    Uninstall,
    Status,
    Export {
        file: PathBuf,
    },
    Import {
        file: PathBuf,
        sha256: Option<String>,
    },
    Paths,
    Version,
    Help,
}

#[derive(Debug)]
pub struct Cli {
    pub command: Command,
    pub config: Option<PathBuf>,
    pub overrides: Overrides,
}

/// Parse the arguments after the program name. Flags may come before or after
/// the command.
pub fn parse(args: &[String]) -> Result<Cli, String> {
    let mut config = None;
    let mut overrides = Overrides::default();
    let mut user = None;
    let mut no_start = false;
    let mut sha256 = None;
    let mut positional: Vec<String> = Vec::new();

    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| -> Result<String, String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match a.as_str() {
            "--config" => config = Some(PathBuf::from(value("--config")?)),
            "--data-dir" => overrides.data = Some(PathBuf::from(value("--data-dir")?)),
            "--config-dir" => overrides.config = Some(PathBuf::from(value("--config-dir")?)),
            "--log-dir" => overrides.log = Some(PathBuf::from(value("--log-dir")?)),
            "--user" => user = Some(value("--user")?),
            "--sha256" => sha256 = Some(value("--sha256")?.to_ascii_lowercase()),
            "--no-start" => no_start = true,
            "-h" | "--help" => positional.push("help".into()),
            "-V" | "--version" => positional.push("version".into()),
            s if s.starts_with("--") => return Err(format!("unknown flag {s}")),
            s => positional.push(s.to_string()),
        }
    }

    let mut pos = positional.into_iter();
    let name = pos.next().ok_or("missing command (try `flynnosd help`)")?;
    let rest: Vec<String> = pos.collect();
    let exactly = |n: usize, what: &str| -> Result<(), String> {
        if rest.len() == n {
            Ok(())
        } else {
            Err(format!("`{name}` takes {what}"))
        }
    };
    let flags_ok = |allowed: &[&str]| -> Result<(), String> {
        for (flag, set) in [
            ("--user", user.is_some()),
            ("--no-start", no_start),
            ("--sha256", sha256.is_some()),
        ] {
            if set && !allowed.contains(&flag) {
                return Err(format!("{flag} does not apply to `{name}`"));
            }
        }
        Ok(())
    };
    let command = match name.as_str() {
        "run" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Run
        }
        "install" => {
            exactly(0, "no arguments")?;
            flags_ok(&["--user", "--no-start"])?;
            Command::Install {
                user,
                start: !no_start,
            }
        }
        "uninstall" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Uninstall
        }
        "status" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Status
        }
        "paths" => {
            exactly(0, "no arguments")?;
            flags_ok(&[])?;
            Command::Paths
        }
        "export" => {
            exactly(1, "one argument: the archive file to create")?;
            flags_ok(&[])?;
            Command::Export {
                file: PathBuf::from(&rest[0]),
            }
        }
        "import" => {
            exactly(1, "one argument: the archive file to read")?;
            flags_ok(&["--sha256"])?;
            Command::Import {
                file: PathBuf::from(&rest[0]),
                sha256,
            }
        }
        "version" => Command::Version,
        "help" => Command::Help,
        other => return Err(format!("unknown command `{other}` (try `flynnosd help`)")),
    };
    Ok(Cli {
        command,
        config,
        overrides,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Cli, String> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn commands_and_flags_in_any_order() {
        let c = p(&["--data-dir", "/d", "run", "--config", "/c.toml"]).unwrap();
        assert_eq!(c.command, Command::Run);
        assert_eq!(c.config, Some(PathBuf::from("/c.toml")));
        assert_eq!(c.overrides.data, Some(PathBuf::from("/d")));
        assert_eq!(
            p(&["install", "--user", "svc", "--no-start"])
                .unwrap()
                .command,
            Command::Install {
                user: Some("svc".into()),
                start: false
            }
        );
        assert_eq!(
            p(&["import", "a.x", "--sha256", "ABC"]).unwrap().command,
            Command::Import {
                file: "a.x".into(),
                sha256: Some("abc".into())
            }
        );
        assert_eq!(p(&["--version"]).unwrap().command, Command::Version);
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(p(&[]).unwrap_err().contains("missing command"));
        assert!(p(&["frobnicate"]).unwrap_err().contains("unknown command"));
        assert!(p(&["run", "--bogus"]).unwrap_err().contains("unknown flag"));
        assert!(p(&["export"]).unwrap_err().contains("one argument"));
        assert!(p(&["run", "extra"]).unwrap_err().contains("no arguments"));
        assert!(p(&["--config"]).unwrap_err().contains("needs a value"));
        assert!(
            p(&["run", "--no-start"])
                .unwrap_err()
                .contains("does not apply")
        );
    }
}
