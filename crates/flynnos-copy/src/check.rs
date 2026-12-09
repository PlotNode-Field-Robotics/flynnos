//! `flynnos-copy check-config`: look at the `[copy]` settings and at what they
//! point to, before the first (or the next) run. It reads no key bytes, opens
//! no door and makes no network call; it creates nothing. The report names
//! problems by code only (never a path or a value).

use crate::config::{CopyConfig, Mode};
use crate::copy::remote_ok;
use serde_json::{Value, json};
use std::path::Path;

pub const SCHEMA: &str = "copy-config/1";

/// The result of the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub mode: Mode,
    /// Codes of what is wrong, in a fixed order. Empty means ready.
    pub problems: Vec<&'static str>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }

    pub fn summary_json(&self) -> Value {
        json!({
            "schema": SCHEMA,
            "ok": self.ok(),
            "mode": self.mode.as_str(),
            "problems": self.problems,
        })
    }
}

#[cfg(unix)]
fn mode_bits(m: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode()
}

#[cfg(not(unix))]
fn mode_bits(_: &std::fs::Metadata) -> u32 {
    0o600
}

/// A regular file (not a link) this process can open.
fn plain_file(p: &Path) -> Option<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(p).ok()?;
    (m.is_file() && std::fs::File::open(p).is_ok()).then_some(m)
}

/// Check one configuration against the machine it runs on. `git_program` is
/// the git the copy will run.
pub fn check(cfg: &CopyConfig, git_program: &str) -> Report {
    let mut p: Vec<&'static str> = Vec::new();
    if cfg.mode == Mode::Write && !remote_ok(&cfg.remote) {
        p.push("remote_not_github");
    }
    match &cfg.deploy_key_path {
        None => p.push("no_deploy_key"),
        Some(k) => match plain_file(k) {
            None => p.push("deploy_key_missing"),
            // a key other users can read or write is a key that leaked
            Some(m) if mode_bits(&m) & 0o077 != 0 => p.push("deploy_key_mode"),
            Some(_) => {}
        },
    }
    match &cfg.known_hosts_path {
        None => p.push("no_known_hosts"),
        Some(h) => match plain_file(h) {
            None => p.push("known_hosts_missing"),
            Some(m) if mode_bits(&m) & 0o022 != 0 => p.push("known_hosts_writable"),
            Some(_) => {}
        },
    }
    if !cfg.state_dir.is_dir() {
        p.push("state_dir_missing");
    }
    if !Path::new(git_program).is_file() {
        p.push("git_missing");
    }
    Report {
        mode: cfg.mode,
        problems: p,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("fcopy-chk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn file(p: &Path, mode: u32) {
        std::fs::write(p, "x").unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn cfg(d: &Path) -> CopyConfig {
        CopyConfig {
            mode: Mode::Write,
            state_dir: d.to_path_buf(),
            deploy_key_path: Some(d.join("key")),
            known_hosts_path: Some(d.join("kh")),
            ..CopyConfig::default()
        }
    }

    #[test]
    fn a_ready_machine_has_no_problems() {
        let d = tmp("ok");
        file(&d.join("key"), 0o600);
        file(&d.join("kh"), 0o644);
        let git = d.join("git");
        file(&git, 0o755);
        let r = check(&cfg(&d), git.to_str().unwrap());
        assert!(r.ok(), "{:?}", r.problems);
        assert_eq!(r.summary_json()["schema"], SCHEMA);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn each_problem_has_its_own_code_and_no_text() {
        let d = tmp("bad");
        file(&d.join("key"), 0o640);
        file(&d.join("kh"), 0o666);
        let mut c = cfg(&d);
        c.remote = "git@evil.example:o/everything-app.git".into();
        c.state_dir = d.join("nope");
        let r = check(&c, "/nonexistent/git");
        assert_eq!(
            r.problems,
            [
                "remote_not_github",
                "deploy_key_mode",
                "known_hosts_writable",
                "state_dir_missing",
                "git_missing"
            ]
        );
        assert!(!r.summary_json().to_string().contains(d.to_str().unwrap()));
        c.deploy_key_path = None;
        c.known_hosts_path = Some(d.join("absent"));
        let r = check(&c, "/nonexistent/git");
        assert!(r.problems.contains(&"no_deploy_key"));
        assert!(r.problems.contains(&"known_hosts_missing"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_link_is_not_a_key_file() {
        let d = tmp("lnk");
        file(&d.join("real"), 0o600);
        std::os::unix::fs::symlink(d.join("real"), d.join("key")).unwrap();
        file(&d.join("kh"), 0o644);
        let r = check(&cfg(&d), "/usr/bin/git");
        assert!(r.problems.contains(&"deploy_key_missing"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn verify_mode_does_not_need_the_github_remote() {
        let d = tmp("ver");
        file(&d.join("key"), 0o600);
        file(&d.join("kh"), 0o644);
        let mut c = cfg(&d);
        c.mode = Mode::Verify;
        c.remote = "/some/local.git".into();
        let git = d.join("git");
        file(&git, 0o755);
        assert!(check(&c, git.to_str().unwrap()).ok());
        let _ = std::fs::remove_dir_all(&d);
    }
}
