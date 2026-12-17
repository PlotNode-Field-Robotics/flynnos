//! Recording a config change in the ledger (RL-47: one recorded change
//! through TRON).
//!
//! The record is made BEFORE any file is written. If it cannot be made
//! (the service is down, the socket refuses us), nothing is written. A
//! failure after the record is followed by a second record saying so.
//!
//! What goes in the record: who, why, which machine, the plan hash, the
//! generation number, which files and which setting NAMES changed with what
//! each needs. Never a value: a setting's old and new values stay out of the
//! ledger, so a secret-looking one could never land there (RL-51).
//!
//! The channel is flynnosd's owner socket (`<data>/disc.seg.mcp/owner.sock`),
//! the same one `flynnosd owner` uses: it takes local root only, and `flynnos
//! apply` runs as root on ARCADE because it writes /etc/flynnos. The ledger
//! shows the writer as the owner CLI channel, so the real person or agent
//! (`sudo`'s user) is written into the record text itself.

use serde_json::{Value, json};
use std::fmt::Debug;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest summary a checkpoint takes.
const SUMMARY_MAX: usize = 300;
/// How many `done` lines, and how long each, a checkpoint takes.
const DONE_MAX: usize = 20;
const DONE_LEN: usize = 200;
/// The longest reply read from the socket.
const MAX_REPLY: u64 = 1 << 20;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// One generated file in a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub component: String,
    pub path: String,
    pub changed: bool,
}

/// What the ledger is told about one change. No values, ever.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// `apply`, `rollback`, `migrate` or `migrate-undo`.
    pub kind: String,
    pub machine: String,
    pub author: String,
    pub why: String,
    /// The generation about to be recorded, when there is one.
    pub generation: Option<u32>,
    pub plan_hash: String,
    pub files: Vec<FileChange>,
    /// `component.key (IMPACT)` for each changed setting: names only.
    pub settings: Vec<String>,
    /// A rollback: the generation it puts back.
    pub rollback_of: Option<u32>,
    /// The master flynnos.toml is rewritten too (rollback, revert).
    pub master_rewritten: bool,
    /// Set on the follow-up record when the write did not finish.
    pub failed: Option<String>,
}

/// Where a change gets recorded. Tests use their own.
pub trait Recorder: Debug + Send + Sync {
    /// Record the change; the answer is the new record's id(s).
    fn record(&self, c: &Change) -> Result<String, String>;
}

fn clip(s: &str, max: usize) -> String {
    let one_line: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if one_line.chars().count() <= max {
        one_line
    } else {
        format!("{}...", one_line.chars().take(max - 3).collect::<String>())
    }
}

/// The ops that write the record: one checkpoint.
pub fn checkpoint_ops(c: &Change) -> Value {
    let what = match &c.failed {
        None => format!("config {} on {}: applying", c.kind, c.machine),
        Some(_) => format!("config {} on {}: FAILED", c.kind, c.machine),
    };
    let summary = clip(&format!("{what} by {}: {}", c.author, c.why), SUMMARY_MAX);
    let mut done: Vec<String> = Vec::new();
    if let Some(n) = c.generation {
        done.push(format!("generation {n}, plan {}", c.plan_hash));
    } else {
        done.push(format!("plan {}", c.plan_hash));
    }
    if let Some(n) = c.rollback_of {
        done.push(format!("puts generation {n} back"));
    }
    if c.master_rewritten {
        done.push("flynnos.toml is rewritten too".into());
    }
    if let Some(why) = &c.failed {
        done.push(format!("not written: {why}"));
    }
    for f in &c.files {
        done.push(format!(
            "{} {} ({})",
            f.component,
            f.path,
            if f.changed { "changed" } else { "same" }
        ));
    }
    let room = DONE_MAX.saturating_sub(done.len());
    if c.settings.len() <= room {
        done.extend(c.settings.iter().cloned());
    } else if room > 0 {
        done.extend(c.settings.iter().take(room - 1).cloned());
        done.push(format!(
            "and {} more settings",
            c.settings.len() - (room - 1)
        ));
    }
    let done: Vec<String> = done
        .iter()
        .take(DONE_MAX)
        .map(|s| clip(s, DONE_LEN))
        .collect();
    json!([{
        "op": "create",
        "kind": "checkpoint",
        "fields": {
            "summary": summary,
            "done": done,
            "by_kind": "mechanical",
        }
    }])
}

/// The marker a reason carries when the change is not in the ledger.
pub fn unrecorded_why(why: &str) -> String {
    format!("UNRECORDED: {why}")
}

/// Whether anything accepts connections on the owner socket of `data`.
pub fn socket_accepts(data: &Path) -> bool {
    UnixStream::connect(flynnosd::owner::socket_path(data)).is_ok()
}

/// `--unrecorded` is for when the ledger service is not up: refuse it while
/// the socket accepts, and ask for `--yes`.
pub fn check_unrecorded_allowed(data: &Path, yes: bool) -> Result<(), String> {
    if !yes {
        return Err("--unrecorded needs --yes too: it skips the ledger on purpose".into());
    }
    if socket_accepts(data) {
        return Err(
            "the ledger service is running: record this change (leave out --unrecorded)".into(),
        );
    }
    Ok(())
}

/// Whether a change here must be recorded: as root on Linux, or when any of
/// the files it touches is under /etc/flynnos.
pub fn recording_required(is_root_linux: bool, paths: &[&Path]) -> bool {
    is_root_linux || paths.iter().any(|p| p.starts_with("/etc/flynnos"))
}

/// Records through flynnosd's owner socket (local root only: the service
/// checks the caller's uid on its side).
#[derive(Clone, Debug)]
pub struct OwnerSocket {
    /// The service's data dir (the ledger's folder).
    pub data: PathBuf,
    /// The uid the socket and its folder must belong to, and the peer must
    /// be: the service's own user, the owner of its data dir (tests name
    /// their own uid).
    pub owner_uid: u32,
}

impl OwnerSocket {
    /// The trusted uid is whoever owns the data dir: flynnosd runs as its own
    /// service user (not root), so its socket belongs to that user.
    ///
    /// The data dir can come from a command-line flag, so its owner is only
    /// trusted when root controls the whole path above it: every ancestor
    /// from `/` down is a real directory owned by root and not writable by
    /// group or others. Otherwise (a dir under someone's home, under /tmp,
    /// a link, missing) it trusts no one (u32::MAX) and the record fails
    /// before anything is written. The data dir itself must belong to root
    /// or the service user (from root's /etc/passwd), so a user's own folder
    /// directly under a root-owned one (`/home/u`) is refused too.
    /// `/var/lib/flynnos` (owned by the service user, under root's 0755
    /// `/var/lib`) passes.
    pub fn new(data: PathBuf) -> OwnerSocket {
        let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        let mut owners = vec![0];
        owners.extend(passwd_uid(&passwd, crate::bridge::SERVICE_USER));
        let owner_uid = trusted_owner(&data, 0, Path::new("/"), &owners).unwrap_or(u32::MAX);
        OwnerSocket { data, owner_uid }
    }
}

/// The owner of `data` when it is a real directory and every ancestor from
/// `top` (included) down is a real directory owned by `root_uid` and not
/// group- or other-writable. `data` must be absolute and under `top`. Real
/// use passes uid 0 and `/`; tests pass their own uid and a temp folder.
/// The data dir's own owner must be one of `owners`.
pub fn trusted_owner(data: &Path, root_uid: u32, top: &Path, owners: &[u32]) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    if !data.is_absolute() || !data.starts_with(top) || data == top {
        return None;
    }
    let me = std::fs::symlink_metadata(data).ok()?;
    if !me.is_dir() || !owners.contains(&me.uid()) {
        return None;
    }
    let mut cur = data.parent();
    while let Some(dir) = cur {
        let m = std::fs::symlink_metadata(dir).ok()?;
        if !m.is_dir() || m.uid() != root_uid || m.mode() & 0o022 != 0 {
            return None;
        }
        if dir == top {
            return Some(me.uid());
        }
        cur = dir.parent();
    }
    None
}

impl Recorder for OwnerSocket {
    fn record(&self, c: &Change) -> Result<String, String> {
        use std::os::unix::fs::MetadataExt;
        let sock = flynnosd::owner::socket_path(&self.data);
        // the socket and its folder must be ours to trust (root's, in real use)
        for p in [sock.parent().unwrap_or(&sock), sock.as_path()] {
            let m = std::fs::symlink_metadata(p)
                .map_err(|e| format!("cannot look at {}: {e}", p.display()))?;
            if m.file_type().is_symlink() || m.uid() != self.owner_uid {
                return Err(format!(
                    "{} is not owned by uid {} (or is a link): refusing to talk to it",
                    p.display(),
                    self.owner_uid
                ));
            }
        }
        let stream = UnixStream::connect(&sock).map_err(|e| {
            format!(
                "cannot reach the ledger service at {} ({e}); is flynnosd running, and are you root?",
                sock.display()
            )
        })?;
        if flynnos_mcp::hub::peer_uid(&stream) != Some(self.owner_uid) {
            return Err(format!(
                "the other end of {} is not uid {}: refusing it",
                sock.display(),
                self.owner_uid
            ));
        }
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let req = json!({ "ops": checkpoint_ops(c) });
        let mut w = &stream;
        writeln!(w, "{req}").map_err(|e| format!("cannot send the record: {e}"))?;
        let mut line = String::new();
        BufReader::new((&stream).take(MAX_REPLY))
            .read_line(&mut line)
            .map_err(|e| format!("no answer from the ledger service: {e}"))?;
        let v: Value = serde_json::from_str(line.trim())
            .map_err(|_| "the ledger service's answer was not JSON".to_string())?;
        if v.get("ok") != Some(&Value::Bool(true)) {
            return Err(format!(
                "the ledger refused the record: {}",
                v["message"].as_str().unwrap_or("no reason given")
            ));
        }
        // an "ok" with no record id counts for nothing
        let id = v["created"]
            .as_array()
            .and_then(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .find(|i| i.starts_with("CP-"))
            })
            .unwrap_or("");
        if id.len() <= 3 || !id[3..].chars().all(|c| c.is_ascii_digit()) {
            return Err(
                "the ledger answered ok but named no checkpoint (CP-n): not recorded".into(),
            );
        }
        Ok(id.to_string())
    }
}

/// Who is changing things. As root the name comes from the kernel's login
/// uid (`/proc/self/loginuid`, set at login and not changeable by the user),
/// never from an environment variable; failing that, from what `sudo` says,
/// labelled so. `flynn` is reserved for the owner: only his own login uid
/// may be named that.
pub fn resolve_author(
    is_root: bool,
    loginuid: Option<u32>,
    passwd: &str,
    sudo_uid: Option<&str>,
    sudo_user: Option<&str>,
    env_author: Option<&str>,
    user: Option<&str>,
) -> Result<String, String> {
    let name_of = |uid: u32| {
        passwd.lines().find_map(|l| {
            let mut f = l.split(':');
            let (n, _, u) = (f.next()?, f.next()?, f.next()?);
            (u.parse::<u32>().ok() == Some(uid)).then(|| n.to_string())
        })
    };
    if !is_root {
        return Ok(env_author.or(user).unwrap_or("unknown").to_string());
    }
    let login = loginuid.filter(|u| *u != u32::MAX);
    let login_name = login.and_then(name_of);
    let sudo_name = sudo_uid
        .and_then(|u| u.parse::<u32>().ok())
        .and_then(name_of)
        .or_else(|| sudo_user.map(String::from));
    let sudo_uid_n = sudo_uid.and_then(|u| u.parse::<u32>().ok());
    match (login_name, sudo_name) {
        // the login uid survives `sudo -iu` and `su`: bare flynn only when
        // sudo is missing or is the same person
        (Some(l), None) => Ok(l),
        (Some(l), Some(_)) if sudo_uid_n.is_none() || sudo_uid_n == login => Ok(l),
        (Some(l), Some(sn)) if sn == l => Ok(l),
        (Some(l), Some(sn)) if sn == "flynn" => Err(format!(
            "the name flynn is reserved for the owner's own login; sudo's say-so is not proof (login {l})"
        )),
        (Some(l), Some(sn)) => Ok(format!("{sn} (sudo; login {l})")),
        (None, Some(n)) if n == "flynn" => Err(
            "the name flynn is reserved for the owner's own login; sudo's say-so is not proof"
                .into(),
        ),
        (None, Some(n)) => Ok(format!("{n} (as reported by sudo)")),
        (None, None) => Ok("root (login user unknown)".into()),
    }
}

/// The uid of `user` in a passwd file's text, if it is listed.
pub fn passwd_uid(passwd: &str, user: &str) -> Option<u32> {
    passwd.lines().find_map(|l| {
        let mut f = l.split(':');
        (f.next()? == user).then_some(())?;
        f.nth(1)?.parse().ok()
    })
}
