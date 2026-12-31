//! tentacle-fleet: keep every device's Tentacle on the newest attested
//! release (FT-1239). Run by a timer on ARCADE; see deploy/arcade-update/README.md.
//!
//! Environment (a file of VAR=value lines read by the unit; names files and
//! settings only, never a key):
//!   TENTACLE_FLEET_STATE   state folder (default /var/lib/tentacle-fleet)
//!   TENTACLE_FLEET_REPO    default PlotNode-Field-Robotics/flynnos
//!   TENTACLE_FLEET_CANARY  device name updated first (default ARCADE)
//!   TENTACLE_FLEET_AGENT   agent name on the door (default tentacle-fleet)
//!   TENTACLE_FLEET_HEALTH_WAIT_S  default 300
//!   TENTACLE_FLEET_BEHIND_DAYS    default 7 (then one ticket per release line)
//!   TENTACLE_FLEET_PLANNED  Kora's planned-work folder (default <state>/planned, read by Kora)
//!   FLYNNOS_MCP            default /usr/local/bin/flynnos-mcp
//!   FLYNNOS_DATA           default /var/lib/flynnos/disc.seg
//!   GH                     default gh
//!   CREDENTIALS_DIRECTORY  systemd's; gh-token inside is the read-only token
//! `--dry-run`: decide and print, change and write nothing.

use flynnos_mcp::fleet::real::{GhCli, McpFlynn, SystemClock};
use flynnos_mcp::fleet::rollout::{Config, run_once};
use flynnos_mcp::fleet::state::State;
use std::path::PathBuf;

fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.to_owned())
}

const USAGE: &str = "tentacle-fleet [--dry-run]";

#[derive(Debug, PartialEq)]
enum Asked {
    Help,
    Run { dry_run: bool },
}

/// Reads the command line. A word this program does not know is refused: a
/// mistyped `--dry-run` must never turn into a real rollout.
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Asked, String> {
    let (mut help, mut dry_run) = (false, false);
    for a in args {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--help" | "-h" => help = true,
            _ => {
                return Err(format!(
                    "unknown argument {a:?}. Nothing was done. Usage: {USAGE}"
                ));
            }
        }
    }
    Ok(if help {
        Asked::Help
    } else {
        Asked::Run { dry_run }
    })
}

fn main() {
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let dry_run = match parse_args(args) {
        Ok(Asked::Run { dry_run }) => dry_run,
        Ok(Asked::Help) => {
            println!("{USAGE}");
            return;
        }
        Err(e) => die(&e),
    };
    let state_dir = PathBuf::from(env("TENTACLE_FLEET_STATE", "/var/lib/tentacle-fleet"));
    let state = match State::open(&state_dir) {
        Ok(s) => s,
        Err(e) => die(&e),
    };
    // one run at a time
    let lock = match std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state_dir.join("lock"))
    {
        Ok(f) => f,
        Err(e) => die(&format!("lock file: {e}")),
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            println!("tentacle-fleet: another run holds the lock");
            return;
        }
        Err(std::fs::TryLockError::Error(e)) => die(&format!("lock file: {e}")),
    }
    let mut cfg = Config {
        repo: env(
            "TENTACLE_FLEET_REPO",
            flynnos_mcp::fleet::release::REPO_DEFAULT,
        ),
        canary: env("TENTACLE_FLEET_CANARY", "ARCADE"),
        health_wait_s: env("TENTACLE_FLEET_HEALTH_WAIT_S", "300")
            .parse()
            .unwrap_or(300),
        work_dir: state_dir.join("work"),
        dry_run,
        behind_days: env("TENTACLE_FLEET_BEHIND_DAYS", "7").parse().unwrap_or(7),
        ..Config::default()
    };
    cfg.work_dir = state_dir.join("work");
    let token = std::env::var("CREDENTIALS_DIRECTORY")
        .ok()
        .map(|d| PathBuf::from(d).join("gh-token"));
    let gh = GhCli::new(&env("GH", "gh"), &cfg.repo, token.as_deref());
    let mut flynn = match McpFlynn::start(
        &env("FLYNNOS_MCP", "/usr/local/bin/flynnos-mcp"),
        &env("FLYNNOS_DATA", "/var/lib/flynnos/disc.seg"),
        &env("TENTACLE_FLEET_AGENT", "tentacle-fleet"),
        &cfg.epic,
    ) {
        Ok(f) => f.with_planned_dir(planned_dir(&state_dir)),
        Err(e) => die(&e),
    };
    let rep = run_once(&cfg, &mut flynn, &gh, &SystemClock, &state);
    let _ = std::fs::remove_dir_all(&cfg.work_dir);
    let line = rep.line();
    println!("tentacle-fleet: {line}");
    if !dry_run {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        state.log(&format!("{now} {line}"));
    }
    // A refusal or a failure is a failed run: the unit shows red. Kora counts
    // failed runs from systemd's lines about the unit and speaks up after
    // several in a row, or at once for a release whose files do not check out.
    if rep.exit_code() != 0 {
        std::process::exit(rep.exit_code());
    }
}

/// Where windows are written: `TENTACLE_FLEET_PLANNED`, else the updater's own
/// state folder (the only place its service may write), made private. An
/// empty setting turns it off. Kora reads this folder; see `kora::windows`.
fn planned_dir(state_dir: &std::path::Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let d = match std::env::var("TENTACLE_FLEET_PLANNED") {
        Ok(p) if p.is_empty() => return None,
        Ok(p) => PathBuf::from(p),
        Err(_) => state_dir.join("planned"),
    };
    std::fs::create_dir_all(&d).ok()?;
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).ok()?;
    Some(d)
}

fn die(m: &str) -> ! {
    eprintln!("tentacle-fleet: {m}");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::{Asked, parse_args};

    fn parse(words: &[&str]) -> Result<Asked, String> {
        parse_args(words.iter().map(|w| (*w).to_owned()))
    }

    #[test]
    fn only_known_words_are_accepted() {
        assert_eq!(parse(&[]), Ok(Asked::Run { dry_run: false }));
        assert_eq!(parse(&["--dry-run"]), Ok(Asked::Run { dry_run: true }));
        assert_eq!(parse(&["-h"]), Ok(Asked::Help));
        assert_eq!(parse(&["--dry-run", "--help"]), Ok(Asked::Help));
    }

    #[test]
    fn a_mistyped_dry_run_never_runs() {
        for wrong in [
            "--dryrun",
            "--dry_run",
            "dry-run",
            "-n",
            "--dry-run=true",
            "",
        ] {
            let e = parse(&[wrong]).unwrap_err();
            assert!(e.contains("Nothing was done"), "{wrong}: {e}");
        }
        assert!(parse(&["--dry-run", "extra"]).is_err());
    }
}
