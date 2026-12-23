//! `flynnos-copy check-config`: look at the `[copy]` settings and at what they
//! point to, before the first (or the next) run. It reads no key bytes, opens
//! no door and makes no network call; it creates nothing. The report names
//! problems by code only (never a path or a value).

use crate::config::{CopyConfig, Mode};
use crate::copy::remote_ok;
use crate::state::{LAST_GOOD_FILE, LastRun};
use serde_json::{Value, json};
use std::path::Path;

pub const SCHEMA: &str = "copy-config/1";

/// GitHub's published ed25519 host key fingerprint (docs.github.com, "GitHub's
/// SSH key fingerprints"). The pinned known_hosts must hold exactly this key.
pub const GITHUB_ED25519: &str = "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU";

/// The fingerprint of the one `github.com ssh-ed25519 <key>` line in a
/// known_hosts text; `None` when the text is anything else (more lines, other
/// hosts or key types, a bad key).
pub fn known_hosts_fingerprint(text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let mut f = line.split_whitespace();
    let (host, kind, key) = (f.next()?, f.next()?, f.next()?);
    if host != "github.com" || kind != "ssh-ed25519" {
        return None;
    }
    let blob = crate::util::base64_decode(key)?;
    let b = crate::util::base64(&disc_sha256::sha256(&blob));
    Some(format!("SHA256:{}", b.trim_end_matches('=')))
}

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
    check_with(cfg, git_program, GITHUB_ED25519)
}

/// [`check`] against a given expected host key fingerprint (tests).
pub fn check_with(cfg: &CopyConfig, git_program: &str, expected_fp: &str) -> Report {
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
            Some(_) => {
                let fp = std::fs::read_to_string(h)
                    .ok()
                    .and_then(|t| known_hosts_fingerprint(&t));
                if fp.as_deref() != Some(expected_fp) {
                    p.push("known_hosts_fingerprint");
                }
            }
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

pub const AGE_SCHEMA: &str = "copy-check/1";

/// How old the last good copy may be: one missed night plus slack.
pub const MAX_AGE_HOURS: u64 = 36;

/// How far ahead of the clock a good copy's time may be.
const MAX_AHEAD_SECS: u64 = 3600;

/// Keep `run` as the last good copy, when it is one: a write run that exited
/// 0. Any other run leaves the record as it is.
pub fn keep_last_good(state_dir: &Path, run: &LastRun, exit_code: u8) -> std::io::Result<()> {
    if exit_code != crate::copy::exit::OK || run.mode != Mode::Write.as_str() {
        return Ok(());
    }
    run.save(&state_dir.join(LAST_GOOD_FILE))
}

/// What the run records in `state_dir` say about the copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Age {
    /// Codes of what is wrong. Empty means a recent good copy exists.
    pub problems: Vec<&'static str>,
    /// Whole hours since the last good copy, when one is on record.
    pub age_hours: Option<u64>,
}

impl Age {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }

    pub fn summary_json(&self) -> Value {
        json!({
            "schema": AGE_SCHEMA,
            "ok": self.ok(),
            "age_hours": self.age_hours,
            "problems": self.problems,
        })
    }
}

/// Is the last good copy (a write run that exited 0) recent enough, and did
/// the latest write run succeed? Only reads.
pub fn age(state_dir: &Path, now: u64, max_age_hours: u64) -> Age {
    let mut problems = Vec::new();
    let last = LastRun::load(&state_dir.join("last.json"));
    let good = |r: &LastRun| r.mode == Mode::Write.as_str() && r.status == "ok";
    match &last {
        Err(_) => problems.push("last_run_unreadable"),
        Ok(Some(r)) if r.mode == Mode::Write.as_str() && r.status != "ok" => {
            problems.push("last_run_failed");
        }
        Ok(_) => {}
    }
    // a copy from before the last-good file has only `last.json`
    let at = match LastRun::load(&state_dir.join(LAST_GOOD_FILE)) {
        Ok(Some(r)) => Some(r.at),
        _ => last.ok().flatten().filter(good).map(|r| r.at),
    };
    let age_secs = at.map(|at| now.saturating_sub(at));
    // a time well ahead of the clock (it stepped back) would read as age 0
    // until the clock passes it again
    if at.is_some_and(|at| at > now.saturating_add(MAX_AHEAD_SECS)) {
        problems.push("good_copy_in_future");
    }
    match age_secs {
        None => problems.push("no_good_copy"),
        Some(a) if a > max_age_hours.saturating_mul(3600) => problems.push("good_copy_stale"),
        Some(_) => {}
    }
    Age {
        problems,
        age_hours: age_secs.map(|a| a / 3600),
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

    /// A known_hosts with one synthetic key, and the fingerprint it must give.
    fn kh(p: &Path, mode: u32) -> String {
        let blob = b"synthetic host key blob";
        std::fs::write(
            p,
            format!("github.com ssh-ed25519 {}\n", crate::util::base64(blob)),
        )
        .unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        let b = crate::util::base64(&disc_sha256::sha256(blob));
        format!("SHA256:{}", b.trim_end_matches('='))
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
        let fp = kh(&d.join("kh"), 0o644);
        let git = d.join("git");
        file(&git, 0o755);
        let r = check_with(&cfg(&d), git.to_str().unwrap(), &fp);
        assert!(r.ok(), "{:?}", r.problems);
        // the real pin does not match a synthetic key
        let r = check(&cfg(&d), git.to_str().unwrap());
        assert_eq!(r.problems, ["known_hosts_fingerprint"]);
        assert_eq!(r.summary_json()["schema"], SCHEMA);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn each_problem_has_its_own_code_and_no_text() {
        let d = tmp("bad");
        file(&d.join("key"), 0o640);
        kh(&d.join("kh"), 0o666);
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
        kh(&d.join("kh"), 0o644);
        let r = check(&cfg(&d), "/usr/bin/git");
        assert!(r.problems.contains(&"deploy_key_missing"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn verify_mode_does_not_need_the_github_remote() {
        let d = tmp("ver");
        file(&d.join("key"), 0o600);
        let fp = kh(&d.join("kh"), 0o644);
        let mut c = cfg(&d);
        c.mode = Mode::Verify;
        c.remote = "/some/local.git".into();
        let git = d.join("git");
        file(&git, 0o755);
        assert!(check_with(&c, git.to_str().unwrap(), &fp).ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_one_github_ed25519_line_gives_a_fingerprint() {
        let k = crate::util::base64(b"k");
        let one = format!("github.com ssh-ed25519 {k}\n");
        assert!(known_hosts_fingerprint(&one).is_some());
        assert!(known_hosts_fingerprint(&format!("{one}{one}")).is_none());
        assert!(known_hosts_fingerprint(&format!("evil.example ssh-ed25519 {k}")).is_none());
        assert!(known_hosts_fingerprint(&format!("github.com ssh-rsa {k}")).is_none());
        assert!(known_hosts_fingerprint("github.com ssh-ed25519 !!!").is_none());
        assert!(known_hosts_fingerprint("").is_none());
    }

    #[test]
    fn a_different_key_is_a_fingerprint_mismatch() {
        let d = tmp("fp");
        file(&d.join("key"), 0o600);
        kh(&d.join("kh"), 0o644);
        let git = d.join("git");
        file(&git, 0o755);
        let r = check_with(&cfg(&d), git.to_str().unwrap(), "SHA256:other");
        assert_eq!(r.problems, ["known_hosts_fingerprint"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
