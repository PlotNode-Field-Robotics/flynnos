//! The systemd journal as a source (feature `journald`, Linux).
//!
//! Runs `journalctl -f -o json` through a [`Runner`] (so tests feed lines
//! from a fake) and turns each JSON line into a [`Record`]: kernel lines go
//! to `kernel`, unit lines to `systemd.<unit>`. Only the message, priority,
//! time and unit are read; host names, ids and the rest are left out.

use crate::bus::LogBus;
use crate::entry::{Level, Record, Source};
use serde_json::Value;
use std::io::{self, BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// The program and arguments: follow, JSON, no backlog.
/// An absolute path, so a `journalctl` earlier on `PATH` is never run.
pub const PROGRAM: &str = "/usr/bin/journalctl";
pub const ARGS: &[&str] = &["-f", "-o", "json", "--lines=0", "--no-pager"];

/// A started command: its stdout as lines, and a way to stop it from
/// another thread (which ends the line stream).
pub struct Running {
    pub lines: Box<dyn BufRead + Send>,
    pub stop: Box<dyn Fn() + Send + Sync>,
}

/// Starts a command. The real one is [`ProcessRunner`]; tests use a fake.
pub trait Runner {
    fn start(&self, program: &str, args: &[&str]) -> io::Result<Running>;
}

/// The program to run: the path given if it exists, else the same file
/// name found on `PATH` (as an absolute path), else nothing.
pub fn resolve(program: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(program);
    if p.is_file() {
        return Some(p.to_path_buf());
    }
    let name = p.file_name()?;
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|c| c.is_file())
}

/// Runs the real program, stdout piped, stdin and stderr closed. The program
/// is [`PROGRAM`], or `journalctl` on `PATH` when that is missing.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessRunner;

impl Runner for ProcessRunner {
    fn start(&self, program: &str, args: &[&str]) -> io::Result<Running> {
        let program = resolve(program).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let mut child: Child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let out = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no stdout"))?;
        let child = Arc::new(Mutex::new(child));
        Ok(Running {
            lines: Box::new(BufReader::new(out)),
            stop: Box::new(move || {
                let mut c = child.lock().unwrap_or_else(|e| e.into_inner());
                let _ = c.kill();
                let _ = c.wait();
            }),
        })
    }
}

/// syslog priority (0 emerg .. 7 debug) to a level.
fn level_of(p: &str) -> Level {
    match p.trim().parse::<u8>() {
        Ok(0..=3) => Level::Error,
        Ok(4) => Level::Warn,
        Ok(5 | 6) => Level::Info,
        Ok(_) => Level::Debug,
        Err(_) => Level::Info,
    }
}

/// A journal field as text: a string, or a byte array (non-UTF-8 values).
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => {
            let bytes: Option<Vec<u8>> = a
                .iter()
                .map(|b| b.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect();
            bytes.map(|b| String::from_utf8_lossy(&b).into_owned())
        }
        _ => None,
    }
}

/// A unit name as the feed groups it: the instance after `@` is dropped (so
/// no uid or tty reaches a source name: `user@1000.service` is `user`),
/// short-lived units are grouped (`session-*.scope` is `session`, other
/// scopes `scope`, `run-*` transient units `run`), and the type suffix goes.
pub fn unit_group(u: &str) -> String {
    let scope = u.ends_with(".scope");
    let base = u.split('@').next().unwrap_or(u);
    let base = [
        ".service", ".scope", ".socket", ".timer", ".mount", ".slice", ".target", ".path",
        ".device", ".swap",
    ]
    .iter()
    .find_map(|sfx| base.strip_suffix(sfx))
    .unwrap_or(base);
    if base.starts_with("session-") {
        "session".into()
    } else if scope {
        "scope".into()
    } else if base.starts_with("run-") {
        "run".into()
    } else if base.is_empty() {
        "unit".into()
    } else {
        base.into()
    }
}

/// A parsed line and the raw unit names it came from (for skipping).
fn parse(line: &str) -> Option<(Record, Vec<String>)> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let o = v.as_object()?;
    let msg = text(o.get("MESSAGE")?)?;
    let level = o
        .get("PRIORITY")
        .and_then(text)
        .map_or(Level::Info, |p| level_of(&p));
    let kernel = o.get("_TRANSPORT").and_then(Value::as_str) == Some("kernel");
    let sys_unit = o.get("_SYSTEMD_UNIT").and_then(text);
    let user_unit = o.get("_SYSTEMD_USER_UNIT").and_then(text);
    let raw: Vec<String> = sys_unit.iter().chain(user_unit.iter()).cloned().collect();
    let (source, unit) = if kernel {
        (Source::sanitize("kernel"), None)
    } else if let Some(u) = &user_unit {
        let g = unit_group(u);
        (Source::sanitize("systemd.user").child(&g), Some(g))
    } else if let Some(u) = sys_unit
        .clone()
        .or_else(|| o.get("SYSLOG_IDENTIFIER").and_then(text))
    {
        let g = unit_group(&u);
        (Source::sanitize("systemd").child(&g), Some(g))
    } else {
        (Source::sanitize("systemd"), None)
    };
    let mut r = Record::new(source, level, msg);
    if let Some(us) = o
        .get("__REALTIME_TIMESTAMP")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
    {
        r = r.at(us / 1000);
    }
    if let Some(u) = unit {
        r = r.field("unit", u);
    }
    Some((r, raw))
}

/// One `journalctl -o json` line as a record; `None` for lines that are not
/// a journal entry or carry no message. Kernel lines go to `kernel`, system
/// units to `systemd.<unit>`, user units to `systemd.user.<unit>` (grouped by
/// [`unit_group`]). Only the message, priority, time and unit are read.
pub fn parse_line(line: &str) -> Option<Record> {
    parse(line).map(|(r, _)| r)
}

/// Is this line from one of the skipped units (by unit name prefix, system
/// or user unit)?
fn skipped(raw: &[String], skip_units: &[String]) -> bool {
    raw.iter()
        .any(|u| skip_units.iter().any(|s| u.starts_with(s.as_str())))
}

/// Feed every line to the bus until the stream ends, leaving out the
/// `skip_units` (the service's own unit, which logs to the bus directly).
/// Returns the number of records taken.
pub fn pump(lines: impl BufRead, bus: &LogBus, skip_units: &[String]) -> u64 {
    let mut n = 0;
    for line in lines.lines() {
        let Ok(line) = line else { break };
        if let Some((r, raw)) = parse(&line)
            && !skipped(&raw, skip_units)
        {
            bus.ingest(r);
            n += 1;
        }
    }
    n
}

/// The journal source running on its own thread.
pub struct Journal {
    stop: Box<dyn Fn() + Send + Sync>,
    handle: JoinHandle<u64>,
}

impl Journal {
    /// Has the reader stopped (the command exited or could not be read)?
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    /// Stop the command and wait for the thread. Returns the records taken.
    pub fn stop(self) -> u64 {
        (self.stop)();
        self.handle.join().unwrap_or(0)
    }
}

/// Start following the journal into `bus`, leaving out `skip_units` (unit
/// name prefixes). Fails if the program cannot start (no journalctl, as on
/// macOS).
pub fn spawn(bus: Arc<LogBus>, runner: &dyn Runner, skip_units: &[&str]) -> io::Result<Journal> {
    let skip: Vec<String> = skip_units.iter().map(|s| (*s).to_owned()).collect();
    let Running { lines, stop } = runner.start(PROGRAM, ARGS)?;
    let handle = std::thread::Builder::new()
        .name("iotower-journald".into())
        .spawn(move || {
            let n = pump(lines, &bus, &skip);
            bus.log(
                "iotower",
                Level::Info,
                "journald source stopped",
                &[("records", &n.to_string())],
            );
            n
        })?;
    Ok(Journal { stop, handle })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::{Config, Filter};
    use crate::{MASK, ManualClock};
    use std::io::Cursor;
    use std::sync::atomic::{AtomicBool, Ordering};

    const LINES: &str = r#"{"MESSAGE":"Started Daily apt download.","PRIORITY":"6","_SYSTEMD_UNIT":"apt-daily.service","__REALTIME_TIMESTAMP":"1784116800123456","_HOSTNAME":"box-1","_MACHINE_ID":"0000"}
{"MESSAGE":"usb 1-1: new high-speed USB device number 4","PRIORITY":"6","_TRANSPORT":"kernel","__REALTIME_TIMESTAMP":"1784116801000000"}
not json
{"PRIORITY":"3"}
{"MESSAGE":[104,105,255],"PRIORITY":"2","SYSLOG_IDENTIFIER":"sudo"}
{"MESSAGE":"login with token=abc123","PRIORITY":"4","SYSLOG_IDENTIFIER":"sshd"}
{"MESSAGE":"chatty","PRIORITY":"7","SYSLOG_IDENTIFIER":"x"}
"#;

    #[test]
    fn lines_parse_into_sources_levels_and_times() {
        let r = parse_line(LINES.lines().next().unwrap()).unwrap();
        assert_eq!(r.source.as_str(), "systemd.apt-daily");
        assert_eq!(r.level, Level::Info);
        assert_eq!(r.ts_ms, Some(1_784_116_800_123));
        assert_eq!(r.fields.len(), 1, "only the unit is kept: {:?}", r.fields);
        let k = parse_line(LINES.lines().nth(1).unwrap()).unwrap();
        assert_eq!(k.source.as_str(), "kernel");
        assert!(k.fields.is_empty());
        assert!(parse_line("not json").is_none());
        assert!(parse_line(r#"{"PRIORITY":"3"}"#).is_none());
        let b = parse_line(LINES.lines().nth(4).unwrap()).unwrap();
        assert_eq!((b.level, b.source.as_str()), (Level::Error, "systemd.sudo"));
        assert!(b.message.starts_with("hi"));
        for (p, l) in [
            ("0", Level::Error),
            ("4", Level::Warn),
            ("5", Level::Info),
            ("7", Level::Debug),
            ("?", Level::Info),
        ] {
            assert_eq!(level_of(p), l);
        }
    }

    struct Fake {
        text: &'static str,
        stopped: Arc<AtomicBool>,
    }
    impl Runner for Fake {
        fn start(&self, program: &str, args: &[&str]) -> io::Result<Running> {
            assert_eq!((program, args), (PROGRAM, ARGS));
            let s = self.stopped.clone();
            Ok(Running {
                lines: Box::new(Cursor::new(self.text.as_bytes())),
                stop: Box::new(move || s.store(true, Ordering::SeqCst)),
            })
        }
    }

    struct Missing;
    impl Runner for Missing {
        fn start(&self, _: &str, _: &[&str]) -> io::Result<Running> {
            Err(io::Error::from(io::ErrorKind::NotFound))
        }
    }

    #[test]
    fn a_fake_journal_flows_into_the_bus_masked_and_floored() {
        let bus = Arc::new(LogBus::new(
            Config::default(),
            Arc::new(ManualClock::new(1)),
        ));
        let stopped = Arc::new(AtomicBool::new(false));
        let j = spawn(
            bus.clone(),
            &Fake {
                text: LINES,
                stopped: stopped.clone(),
            },
            &["apt-daily"],
        )
        .unwrap();
        // the fake's stream ends by itself; stop still runs the stop hook
        assert_eq!(j.stop(), 4);
        assert!(stopped.load(Ordering::SeqCst));
        let t = bus.tail(&Filter::default(), None, 100);
        let msgs: Vec<&str> = t.entries.iter().map(|e| e.message.as_str()).collect();
        // the skipped unit is left out
        assert!(!msgs.contains(&"Started Daily apt download."));
        assert!(msgs.iter().any(|m| m.starts_with("usb 1-1")));
        assert!(
            msgs.iter()
                .any(|m| m.contains(MASK) && !m.contains("abc123"))
        );
        // debug is under the info floor
        assert!(!msgs.contains(&"chatty"));
        assert_eq!(bus.summary().unacked, 1);
        assert!(spawn(bus, &Missing, &[]).is_err());
    }
    #[test]
    fn the_program_is_found_by_path_then_on_path() {
        let dir = std::env::temp_dir().join(format!("iotower-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("journalctl-fake");
        std::fs::write(&exe, "").unwrap();
        assert_eq!(resolve(exe.to_str().unwrap()), Some(exe.clone()));
        assert!(resolve("/nonexistent-dir/iotower-no-such-program").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn units_are_grouped_and_carry_no_uid() {
        for (u, g) in [
            ("ssh.service", "ssh"),
            ("user@1000.service", "user"),
            ("getty@tty1.service", "getty"),
            ("session-42.scope", "session"),
            ("app-gnome-firefox-1234.scope", "scope"),
            ("run-u77.service", "run"),
            ("run-r0a1b2c3d4.scope", "scope"),
            ("systemd-journald.socket", "systemd-journald"),
            ("@.service", "unit"),
        ] {
            assert_eq!(unit_group(u), g, "{u}");
        }
        let l = r#"{"MESSAGE":"hi","_SYSTEMD_UNIT":"user@1000.service","_SYSTEMD_USER_UNIT":"pipewire.service"}"#;
        let r = parse_line(l).unwrap();
        assert_eq!(r.source.as_str(), "systemd.user.pipewire");
        let l = r#"{"MESSAGE":"hi","_SYSTEMD_UNIT":"user@1000.service"}"#;
        let r = parse_line(l).unwrap();
        assert_eq!(r.source.as_str(), "systemd.user");
        assert!(!format!("{r:?}").contains("1000"));
        let l = r#"{"MESSAGE":"hi","_SYSTEMD_UNIT":"session-7.scope"}"#;
        assert_eq!(parse_line(l).unwrap().source.as_str(), "systemd.session");
    }

    #[test]
    fn own_lines_are_skipped_by_system_or_user_unit() {
        let bus = LogBus::new(Config::default(), Arc::new(ManualClock::new(1)));
        let text = concat!(
            r#"{"MESSAGE":"mine","_SYSTEMD_UNIT":"flynnosd.service"}"#,
            "\n",
            r#"{"MESSAGE":"mine too","_SYSTEMD_UNIT":"user@1000.service","_SYSTEMD_USER_UNIT":"flynnosd.service"}"#,
            "\n",
            r#"{"MESSAGE":"theirs","_SYSTEMD_UNIT":"ssh.service"}"#,
            "\n"
        );
        let n = pump(
            Cursor::new(text.as_bytes()),
            &bus,
            &["flynnosd".to_string()],
        );
        assert_eq!(n, 1);
        let t = bus.tail(&Filter::default(), None, 10);
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.entries[0].message, "theirs");
    }
}
