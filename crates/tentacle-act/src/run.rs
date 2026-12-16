//! Running an allowed action: fixed argv, cleared environment, no shell,
//! a time limit, and scrubbed, shortened output.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::allow::{Action, Check, DOCKER, SYSTEMCTL};

/// Longest a single program may run.
pub const EXEC_TIMEOUT: Duration = Duration::from_secs(120);
/// Most output kept per action.
pub const MAX_OUTPUT: usize = 2048;
/// The only PATH a program sees.
pub const SAFE_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

/// What running something gave.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExecOutcome {
    /// It worked.
    pub ok: bool,
    /// The exit code, when a program ran and exited.
    pub exit: Option<i32>,
    /// Scrubbed, shortened output, or why it failed.
    pub output: String,
}

/// The side effects, behind a trait so tests never run anything.
pub trait Runner {
    /// Run `argv` (argv[0] is an absolute path) with no shell.
    fn exec(&mut self, argv: &[String], timeout: Duration) -> ExecOutcome;
    /// Does this path exist?
    fn path_exists(&mut self, path: &str) -> bool;
    /// Wait.
    fn sleep(&mut self, d: Duration);
    /// The text of /proc/self/mounts.
    fn mounts(&mut self) -> Result<String, String>;
}

/// The real runner.
#[derive(Debug, Default)]
pub struct SystemRunner;

fn scrub_short(bytes: &[u8]) -> String {
    let mut s = kora_core::Scrubber::new().clean(&String::from_utf8_lossy(bytes));
    if s.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str(" [cut]");
    }
    s.trim().to_string()
}

impl Runner for SystemRunner {
    fn exec(&mut self, argv: &[String], timeout: Duration) -> ExecOutcome {
        let Some((prog, args)) = argv.split_first() else {
            return ExecOutcome {
                ok: false,
                exit: None,
                output: "empty argv".into(),
            };
        };
        let child = Command::new(prog)
            .args(args)
            .env_clear()
            .env("PATH", SAFE_PATH)
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                return ExecOutcome {
                    ok: false,
                    exit: None,
                    output: format!("could not start: {}", e.kind()),
                };
            }
        };
        let mut out = child.stdout.take();
        let mut err = child.stderr.take();
        let t_out = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(o) = out.as_mut() {
                let _ = o.take(64 * 1024).read_to_end(&mut b);
            }
            b
        });
        let t_err = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(e) = err.as_mut() {
                let _ = e.take(64 * 1024).read_to_end(&mut b);
            }
            b
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if start.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break None,
            }
        };
        let mut bytes = t_out.join().unwrap_or_default();
        bytes.extend(t_err.join().unwrap_or_default());
        let output = scrub_short(&bytes);
        match status {
            Some(s) => ExecOutcome {
                ok: s.success(),
                exit: s.code(),
                output,
            },
            None => ExecOutcome {
                ok: false,
                exit: None,
                output: format!("timed out after {}s; {output}", timeout.as_secs()),
            },
        }
    }

    fn path_exists(&mut self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }

    fn mounts(&mut self) -> Result<String, String> {
        std::fs::read_to_string("/proc/self/mounts")
            .map_err(|e| format!("cannot read mounts: {}", e.kind()))
    }
}

/// Undo the octal escapes in /proc/self/mounts (`\040` is a space).
pub fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 4 <= b.len() {
            let oct = &b[i + 1..i + 4];
            if oct.iter().all(|c| (b'0'..=b'7').contains(c))
                && let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(oct), 8)
            {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Is `mount_point` a mount target in this mounts text?
pub fn is_mounted(mounts: &str, mount_point: &str) -> bool {
    mounts
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .any(|m| unescape_mount(m) == mount_point)
}

fn docker_state(runner: &mut dyn Runner, name: &str, format: &str) -> Result<String, ExecOutcome> {
    let argv = vec![
        DOCKER.to_string(),
        "inspect".into(),
        "--format".into(),
        format.into(),
        "--".into(),
        name.to_string(),
    ];
    let out = runner.exec(&argv, Duration::from_secs(30));
    if out.ok {
        Ok(out.output.trim().to_string())
    } else {
        Err(out)
    }
}

fn verdict(ok: bool, what: &str) -> ExecOutcome {
    ExecOutcome {
        ok,
        exit: None,
        output: if ok {
            format!("{what}: yes")
        } else {
            format!("{what}: no")
        },
    }
}

/// Run one allowed action.
pub fn execute(action: &Action, runner: &mut dyn Runner) -> ExecOutcome {
    match action {
        Action::Exec(argv) => runner.exec(argv, EXEC_TIMEOUT),
        Action::WaitForPath(path, limit) => {
            let start = Instant::now();
            let mut waited = Duration::ZERO;
            loop {
                if runner.path_exists(path) {
                    return ExecOutcome {
                        ok: true,
                        exit: None,
                        output: format!("{path} is present"),
                    };
                }
                if waited >= *limit || start.elapsed() >= *limit + Duration::from_secs(5) {
                    return ExecOutcome {
                        ok: false,
                        exit: None,
                        output: format!("{path} did not appear in {}s", limit.as_secs()),
                    };
                }
                runner.sleep(Duration::from_secs(1));
                waited += Duration::from_secs(1);
            }
        }
        Action::Verify(check) => match check {
            Check::MountPresent(m) | Check::MountMissing(m) => match runner.mounts() {
                Ok(text) => {
                    let mounted = is_mounted(&text, m);
                    let want = matches!(check, Check::MountPresent(_));
                    verdict(
                        mounted == want,
                        if want {
                            "mount present"
                        } else {
                            "mount missing"
                        },
                    )
                }
                Err(e) => ExecOutcome {
                    ok: false,
                    exit: None,
                    output: e,
                },
            },
            Check::UnitActive(u) => {
                let argv = vec![
                    SYSTEMCTL.to_string(),
                    "is-active".into(),
                    "--quiet".into(),
                    "--".into(),
                    u.clone(),
                ];
                let out = runner.exec(&argv, Duration::from_secs(30));
                verdict(out.ok, "unit active")
            }
            Check::ContainerRunning(c) | Check::ContainerStopped(c) => {
                match docker_state(runner, c, "{{.State.Running}}") {
                    Ok(s) => {
                        let running = s == "true";
                        let want = matches!(check, Check::ContainerRunning(_));
                        verdict(
                            running == want,
                            if want {
                                "container running"
                            } else {
                                "container stopped"
                            },
                        )
                    }
                    Err(e) => e,
                }
            }
            Check::ContainerHealthy(c) => {
                match docker_state(
                    runner,
                    c,
                    "{{if .State.Health}}{{.State.Health.Status}}{{end}}",
                ) {
                    Ok(s) => verdict(s == "healthy", "container healthy"),
                    Err(e) => e,
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_parse() {
        let m = "/dev/sdb1 /mnt/media\\040drive ext4 rw 0 0\n/dev/sda1 / ext4 rw 0 0\n";
        assert!(is_mounted(m, "/mnt/media drive"));
        assert!(is_mounted(m, "/"));
        assert!(!is_mounted(m, "/mnt/media"));
        assert_eq!(unescape_mount("a\\134b"), "a\\b");
        assert_eq!(unescape_mount("trailing\\04"), "trailing\\04");
    }
}
