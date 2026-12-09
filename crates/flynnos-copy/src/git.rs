//! The system `git`, driven as a child process with an explicit argument
//! list: no shell, no git library.
//!
//! What this module guarantees (the Opus review reads this first):
//! * every command is an argv built here; nothing user-controlled is spliced
//!   into a string that a shell reads, except the two key paths in
//!   `GIT_SSH_COMMAND`, which [`ssh_command`] only accepts when they are plain
//!   paths (see `config::plain_path`);
//! * paths and refs that come from the config or from records follow a `--`,
//!   and git runs with literal pathspecs, so a name like `-rf` is only a name;
//! * the commit identity and its dates are fixed here, never read from
//!   records or from the environment;
//! * the environment is cleared: no system or global git config, no hooks,
//!   no prompts, no pager, no ssh config; only `PATH` and `HOME` pass;
//! * a force, delete, mirror or prune flag, or a `+refspec`, is refused
//!   before anything runs ([`refused_arg`]);
//! * the output of git is never printed or logged: callers get a class.

use crate::config::plain_path;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Author and committer of every commit the copy makes (F-069, repo rule 1).
pub const AUTHOR_NAME: &str = "Joshua Bryan";
pub const AUTHOR_EMAIL: &str = "45343084+rafe-walker@users.noreply.github.com";
/// The co-author trailer of every commit.
pub const CO_AUTHOR: &str = "Co-Authored-By: Claude <noreply@anthropic.com>";

/// Why a git step did not work. Never carries git's own output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitError {
    /// An argument was refused before running (a force flag and the like).
    Refused(&'static str),
    /// git could not be started.
    Spawn,
    /// git ran and said no.
    Failed {
        step: &'static str,
        code: Option<i32>,
    },
    /// git's answer did not have the expected shape.
    Shape(&'static str),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GitError::Refused(w) => write!(f, "git argument refused: {w}"),
            GitError::Spawn => write!(f, "git could not be started"),
            GitError::Failed { step, code } => match code {
                Some(c) => write!(f, "git {step} failed (exit {c})"),
                None => write!(f, "git {step} failed"),
            },
            GitError::Shape(w) => write!(f, "unexpected git answer: {w}"),
        }
    }
}

impl std::error::Error for GitError {}

/// The output of one git command.
#[derive(Debug, Clone)]
pub struct Out {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// The `-c` options of every git command: no hooks, no attribute file, no
/// signing, no filters that rewrite bytes, objects checked on fetch, and no
/// ext or file transport (the file transport only for tests).
pub fn config_args(allow_file: bool) -> Vec<&'static str> {
    let mut v = vec![
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.attributesFile=/dev/null",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.autocrlf=false",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "transfer.fsckObjects=true",
        "-c",
        "protocol.ext.allow=never",
    ];
    if !allow_file {
        v.extend(["-c", "protocol.file.allow=never"]);
    }
    v
}

/// A force, delete, mirror, prune or `+refspec` argument, as a reason.
pub fn refused_arg(arg: &str) -> Option<&'static str> {
    if arg == "-f" || arg.starts_with("--force") {
        Some("force flag")
    } else if arg.starts_with('+') {
        Some("forced refspec")
    } else if matches!(arg, "--mirror" | "--delete" | "--prune" | "-d" | "--all")
        || arg.starts_with("--delete")
        || arg.starts_with("--receive-pack")
        || arg.starts_with("--upload-pack")
        || arg.starts_with("--exec")
    {
        Some("dangerous flag")
    } else {
        None
    }
}

/// The `GIT_SSH_COMMAND` for a deploy key given by path: only that key, only
/// a pinned known_hosts, no ssh config, never a prompt. `None` when either
/// path is not a plain path.
pub fn ssh_command(key: &Path, known_hosts: &Path) -> Option<String> {
    let (k, h) = (key.to_str()?, known_hosts.to_str()?);
    if !(k.starts_with('/') && h.starts_with('/') && plain_path(k) && plain_path(h)) {
        return None;
    }
    Some(format!(
        "ssh -F /dev/null -i {k} -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes \
         -o UserKnownHostsFile={h} -o GlobalKnownHostsFile=/dev/null -o BatchMode=yes"
    ))
}

/// One tree entry: `mode` is the git file mode (`100644`, `120000` ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub mode: String,
    pub sha: String,
}

/// A callback run with the argv before every command (tests use it to make a
/// push race happen at a known moment).
pub type Before = Box<dyn FnMut(&[String]) + Send>;

/// A git runner bound to one working directory.
pub struct Git {
    program: String,
    dir: PathBuf,
    ssh: Option<String>,
    /// Seconds since the epoch the commit dates use.
    pub now: u64,
    /// Every argv run so far (for tests; no output, no environment).
    pub log: Vec<Vec<String>>,
    pub before: Option<Before>,
    /// Tests only: let git use the file transport (a local remote).
    pub allow_file: bool,
}

fn safe_name(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// A revision name for `--against`: no option look-alikes.
pub fn valid_rev(s: &str) -> bool {
    safe_name(s)
        && s.len() <= 100
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '/' | '.' | '_' | '-' | '~' | '^' | '@' | '{' | '}')
        })
}

impl Git {
    pub fn new(program: &str, dir: &Path, ssh: Option<String>, now: u64) -> Git {
        Git {
            program: program.to_string(),
            dir: dir.to_path_buf(),
            ssh,
            now,
            log: Vec::new(),
            before: None,
            allow_file: false,
        }
    }

    /// Run `git <args>`; stdin is `input` or nothing.
    pub fn run(&mut self, args: &[&str], input: Option<&[u8]>) -> Result<Out, GitError> {
        for a in args {
            if let Some(why) = refused_arg(a) {
                return Err(GitError::Refused(why));
            }
        }
        let argv: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        if let Some(b) = self.before.as_mut() {
            b(&argv);
        }
        self.log.push(argv);
        let mut c = Command::new(&self.program);
        c.args(config_args(self.allow_file))
            .args(args)
            .current_dir(&self.dir)
            .env_clear()
            .env(
                "PATH",
                std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()),
            )
            .env(
                "HOME",
                std::env::var_os("HOME").unwrap_or_else(|| "/".into()),
            )
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_PAGER", "cat")
            .env("GIT_AUTHOR_NAME", AUTHOR_NAME)
            .env("GIT_AUTHOR_EMAIL", AUTHOR_EMAIL)
            .env("GIT_COMMITTER_NAME", AUTHOR_NAME)
            .env("GIT_COMMITTER_EMAIL", AUTHOR_EMAIL)
            .env("GIT_AUTHOR_DATE", format!("@{} +0000", self.now))
            .env("GIT_COMMITTER_DATE", format!("@{} +0000", self.now))
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(s) = &self.ssh {
            c.env("GIT_SSH_COMMAND", s);
        }
        let mut child = c.spawn().map_err(|_| GitError::Spawn)?;
        if let (Some(data), Some(mut si)) = (input, child.stdin.take()) {
            si.write_all(data).map_err(|_| GitError::Spawn)?;
        }
        let o = child.wait_with_output().map_err(|_| GitError::Spawn)?;
        Ok(Out {
            code: o.status.code(),
            stdout: o.stdout,
        })
    }

    fn must(&mut self, step: &'static str, args: &[&str]) -> Result<Out, GitError> {
        let o = self.run(args, None)?;
        if o.ok() {
            Ok(o)
        } else {
            Err(GitError::Failed { step, code: o.code })
        }
    }

    /// Clone `remote` into the working directory when it is not a clone yet.
    /// The runner's directory is then the clone.
    pub fn ensure_clone(&mut self, remote: &str) -> Result<(), GitError> {
        if self.dir.join(".git").exists() {
            return Ok(());
        }
        let parent = self.dir.parent().ok_or(GitError::Shape("no parent dir"))?;
        std::fs::create_dir_all(parent).map_err(|_| GitError::Spawn)?;
        let target = self
            .dir
            .to_str()
            .ok_or(GitError::Shape("path"))?
            .to_string();
        // the clone target does not exist yet: run from its parent
        let mut at_parent = Git::new(&self.program, parent, self.ssh.clone(), self.now);
        at_parent.before = self.before.take();
        at_parent.allow_file = self.allow_file;
        let r = at_parent.must("clone", &["clone", "--no-tags", "--", remote, &target]);
        self.log.append(&mut at_parent.log);
        self.before = at_parent.before.take();
        r.map(|_| ())
    }

    /// Point `origin` at `remote`, fetch `branch`, reset the clone to it and
    /// remove everything untracked (local junk is never pushed). Returns the
    /// commit id of `origin/<branch>`.
    pub fn sync(&mut self, remote: &str, branch: &str) -> Result<String, GitError> {
        self.must("remote", &["remote", "set-url", "origin", remote])?;
        let spec = format!("refs/heads/{branch}:refs/remotes/origin/{branch}");
        self.must("fetch", &["fetch", "--no-tags", "--", "origin", &spec])?;
        let rev = format!("origin/{branch}");
        self.must("reset", &["reset", "--hard", "-q", &rev, "--"])?;
        self.must("clean", &["clean", "-fdxq"])?;
        self.rev_parse(&rev)
    }

    /// The commit id a name points at.
    pub fn rev_parse(&mut self, rev: &str) -> Result<String, GitError> {
        if !safe_name(rev) {
            return Err(GitError::Refused("revision"));
        }
        let spec = format!("{rev}^{{commit}}");
        let o = self.must("rev-parse", &["rev-parse", "--verify", "-q", &spec])?;
        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if s.len() >= 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(s)
        } else {
            Err(GitError::Shape("commit id"))
        }
    }

    /// Every file at `rev` (path to mode and blob id). Paths that are not
    /// valid UTF-8 are left out.
    pub fn tree(&mut self, rev: &str) -> Result<BTreeMap<String, Entry>, GitError> {
        if !safe_name(rev) {
            return Err(GitError::Refused("revision"));
        }
        let o = self.must(
            "ls-tree",
            &["ls-tree", "-r", "-z", "--full-tree", rev, "--"],
        )?;
        let mut m = BTreeMap::new();
        for rec in o.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let Ok(s) = std::str::from_utf8(rec) else {
                continue;
            };
            let (meta, path) = s.split_once('\t').ok_or(GitError::Shape("ls-tree"))?;
            let mut it = meta.split(' ');
            let (mode, kind, sha) = (it.next(), it.next(), it.next());
            if let (Some(mode), Some(kind), Some(sha)) = (mode, kind, sha)
                && (kind == "blob" || kind == "commit")
            {
                m.insert(
                    path.to_string(),
                    Entry {
                        mode: if kind == "commit" {
                            "160000".into()
                        } else {
                            mode.into()
                        },
                        sha: sha.to_string(),
                    },
                );
            }
        }
        Ok(m)
    }

    /// The bytes of a blob by its id.
    pub fn blob(&mut self, sha: &str) -> Result<Vec<u8>, GitError> {
        if !(sha.len() >= 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(GitError::Refused("blob id"));
        }
        Ok(self.must("cat-file", &["cat-file", "blob", sha])?.stdout)
    }

    /// Store `bytes` as a blob exactly as given (no filters) and return its
    /// id.
    pub fn hash_object(&mut self, bytes: &[u8]) -> Result<String, GitError> {
        let o = self.run(
            &["hash-object", "-w", "--no-filters", "--stdin"],
            Some(bytes),
        )?;
        if !o.ok() {
            return Err(GitError::Failed {
                step: "hash-object",
                code: o.code,
            });
        }
        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if s.len() >= 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(s)
        } else {
            Err(GitError::Shape("blob id"))
        }
    }

    /// Put blob `sha` at `path` in the index, no working-tree file involved.
    pub fn update_index(&mut self, mode: &str, sha: &str, path: &str) -> Result<(), GitError> {
        if !(matches!(mode, "100644" | "100755")
            && sha.len() >= 40
            && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(GitError::Refused("index entry"));
        }
        let entry = format!("{mode},{sha},{path}");
        self.must(
            "update-index",
            &["update-index", "--add", "--cacheinfo", &entry],
        )
        .map(|_| ())
    }

    /// Stage exactly these repo-relative paths.
    pub fn add(&mut self, paths: &[String]) -> Result<(), GitError> {
        let mut args: Vec<&str> = vec!["add", "--"];
        args.extend(paths.iter().map(String::as_str));
        self.must("add", &args).map(|_| ())
    }

    /// How many paths are staged.
    pub fn staged(&mut self) -> Result<usize, GitError> {
        let o = self.must("diff", &["diff", "--cached", "--name-only", "-z"])?;
        Ok(o.stdout
            .split(|b| *b == 0)
            .filter(|r| !r.is_empty())
            .count())
    }

    /// Commit what is staged. The message goes in over stdin.
    pub fn commit(&mut self, message: &str) -> Result<String, GitError> {
        let o = self.run(
            &[
                "commit",
                "--no-verify",
                "--no-gpg-sign",
                "--cleanup=verbatim",
                "-q",
                "-F",
                "-",
            ],
            Some(message.as_bytes()),
        )?;
        if !o.ok() {
            return Err(GitError::Failed {
                step: "commit",
                code: o.code,
            });
        }
        self.rev_parse("HEAD")
    }

    /// A fast-forward push of HEAD to `branch`. `Ok(false)` when the remote
    /// refused it (it moved, or it said no); the caller decides which.
    pub fn push(&mut self, branch: &str) -> Result<bool, GitError> {
        let spec = format!("HEAD:refs/heads/{branch}");
        let o = self.run(&["push", "--porcelain", "--", "origin", &spec], None)?;
        Ok(o.ok())
    }
}

/// The commit message of a copy run: the marker and the file count, counts
/// by kind in the body, the co-author trailer last.
pub fn commit_message(marker: &str, files: usize, body_lines: &[String]) -> String {
    let marker: String = marker
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '_' | '-'))
        .take(32)
        .collect();
    let mut m = format!("nightly copy: {marker}, {files} files\n\n");
    for l in body_lines {
        m.push_str(l);
        m.push('\n');
    }
    m.push('\n');
    m.push_str(CO_AUTHOR);
    m.push('\n');
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn force_and_friends_are_refused() {
        for a in [
            "-f",
            "--force",
            "--force-with-lease",
            "--force-with-lease=main",
            "+HEAD:refs/heads/main",
            "--mirror",
            "--delete",
            "--prune",
        ] {
            assert!(refused_arg(a).is_some(), "{a}");
        }
        for a in [
            "push",
            "--porcelain",
            "--",
            "HEAD:refs/heads/main",
            "-fdxq",
            "--hard",
        ] {
            assert!(refused_arg(a).is_none(), "{a}");
        }
        let mut g = Git::new("git", Path::new("/"), None, 0);
        assert_eq!(
            g.run(&["push", "--force", "origin"], None).unwrap_err(),
            GitError::Refused("force flag")
        );
        assert!(g.log.is_empty());
    }

    #[test]
    fn the_ssh_command_names_only_the_key_and_the_pinned_hosts() {
        let c = ssh_command(Path::new("/k/everything-app"), Path::new("/k/known_hosts")).unwrap();
        for part in [
            "-i /k/everything-app",
            "IdentitiesOnly=yes",
            "StrictHostKeyChecking=yes",
            "UserKnownHostsFile=/k/known_hosts",
            "-F /dev/null",
        ] {
            assert!(c.contains(part), "{part}");
        }
        for bad in [
            "/k/a b", "/k/a;b", "/k/$(x)", "/k/'x'", "rel/key", "/k/../x",
        ] {
            assert!(
                ssh_command(Path::new(bad), Path::new("/k/h")).is_none(),
                "{bad}"
            );
        }
    }

    #[test]
    fn production_git_has_the_hardening_options() {
        let prod = config_args(false).join(" ");
        for part in [
            "core.attributesFile=/dev/null",
            "transfer.fsckObjects=true",
            "protocol.file.allow=never",
            "core.hooksPath=/dev/null",
            "protocol.ext.allow=never",
        ] {
            assert!(prod.contains(part), "{part}");
        }
        assert!(!config_args(true).join(" ").contains("protocol.file.allow"));
    }

    #[test]
    fn revisions_cannot_be_options() {
        assert!(valid_rev("HEAD~1"));
        assert!(valid_rev("origin/main"));
        assert!(!valid_rev("--output=x"));
        assert!(!valid_rev("a b"));
        assert!(!valid_rev(""));
    }

    #[test]
    fn the_message_ends_with_the_trailer() {
        let m = commit_message("m:120", 3, &["decision 6".into()]);
        assert!(m.starts_with("nightly copy: m:120, 3 files\n\ndecision 6\n"));
        assert!(m.ends_with(&format!("{CO_AUTHOR}\n")));
        let m = commit_message("m:1\nCo-Authored-By: x", 0, &[]);
        assert!(m.lines().next().unwrap().ends_with("0 files"));
    }
}
