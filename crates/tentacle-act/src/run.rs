//! Running an allowed action: fixed argv, cleared environment, no shell,
//! a time limit, and scrubbed, shortened output.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Stdio};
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
    /// The text of /proc/1/mounts.
    fn mounts(&mut self) -> Result<String, String>;
    /// Every name systemd has for a unit ([`crate::alias`]). An error means
    /// it cannot tell, and the step is refused.
    fn unit_names(&mut self, unit: &str) -> Result<Vec<String>, String>;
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

/// Run a program to its end or its time limit. The status (none when it was
/// stopped) and everything it said, as it said it.
fn capture(
    prog: &str,
    args: &[String],
    timeout: Duration,
) -> Result<(Option<ExitStatus>, Vec<u8>), String> {
    let child = Command::new(prog)
        .args(args)
        .env_clear()
        .env("PATH", SAFE_PATH)
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = child.map_err(|e| format!("could not start: {}", e.kind()))?;
    let t_out = reader(child.stdout.take(), 64 * 1024);
    let t_err = reader(child.stderr.take(), 64 * 1024);
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= timeout => {
                kill_group(&mut child);
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    let mut bytes = t_out
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap_or_default();
    bytes.extend(
        t_err
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_default(),
    );
    Ok((status, bytes))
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
        let (status, bytes) = match capture(prog, args, timeout) {
            Ok(c) => c,
            Err(why) => {
                return ExecOutcome {
                    ok: false,
                    exit: None,
                    output: why,
                };
            }
        };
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

    fn unit_names(&mut self, unit: &str) -> Result<Vec<String>, String> {
        let argv = crate::alias::show_argv(unit);
        let (prog, args) = argv.split_first().ok_or("empty argv")?;
        let (status, bytes) = capture(prog, args, crate::alias::SHOW_TIMEOUT)?;
        if !status.is_some_and(|s| s.success()) {
            return Err("systemctl show failed".into());
        }
        // not the scrubbed text: a name it rewrote could hide a denied one
        crate::alias::parse_names(&String::from_utf8_lossy(&bytes))
            .ok_or_else(|| "systemctl gave no names".into())
    }

    fn mounts(&mut self) -> Result<String, String> {
        // the machine's mounts (PID 1's), not whatever this process sees
        std::fs::read_to_string("/proc/1/mounts")
            .map_err(|e| format!("cannot read mounts: {}", e.kind()))
    }
}

/// Undo the octal escapes in a mounts file (`\040` is a space).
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

/// Kill a child's whole process group (it was started as a group leader),
/// so helpers it started cannot keep running or hold the output pipes.
#[allow(unsafe_code)]
fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(child.id())
        && pid > 0
    {
        // SAFETY: kill(2) with a negative pid signals that process group;
        // the group is the child's own (process_group(0) at spawn).
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Read a pipe on a thread; the result arrives on a channel, so a reader
/// that never finishes cannot hang the caller.
fn reader(
    pipe: Option<impl Read + Send + 'static>,
    max: u64,
) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(p) = pipe {
            let _ = p.take(max).read_to_end(&mut b);
        }
        let _ = tx.send(b);
    });
    rx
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
