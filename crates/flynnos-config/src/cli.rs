//! The `flynnos` command line.

use crate::apply::{self, Env, Opts, Targets};
use crate::migrate::{self, Sources};
use crate::model::Config;
use crate::store::{self, Store};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

pub const USAGE: &str = "\
flynnos: the one environment file (flynnos.toml)

  flynnos check
  flynnos show [--machine NAME]
  flynnos apply [--dry-run] [--yes] [--try SECS] [--expect HASH] [--why TEXT]
  flynnos rollback [N] [--yes] [--try SECS] [--why TEXT]
  flynnos gen list | gen show N
  flynnos keep | revert-due | revert-now
  flynnos bridge doctor [--live]
  flynnos migrate [--flynnosd FILE] [--portal FILE] [--out FILE] [--force]
  flynnos version | help

  --config FILE  --machine NAME  --state-dir DIR
  --flynnosd-target FILE  --portal-target FILE
";

const VALUE_FLAGS: &[&str] = &[
    "--config",
    "--machine",
    "--state-dir",
    "--flynnosd-target",
    "--portal-target",
    "--try",
    "--expect",
    "--why",
    "--flynnosd",
    "--portal",
    "--out",
];
const BOOL_FLAGS: &[&str] = &["--dry-run", "--yes", "--force", "--live"];

#[derive(Debug, Default)]
struct Args {
    pos: Vec<String>,
    vals: Vec<(String, String)>,
    flags: Vec<String>,
}

impl Args {
    fn parse(a: &[String]) -> Result<Args, String> {
        let mut r = Args::default();
        let mut it = a.iter();
        while let Some(x) = it.next() {
            if VALUE_FLAGS.contains(&x.as_str()) {
                let v = it.next().ok_or_else(|| format!("{x} needs a value"))?;
                r.vals.push((x.clone(), v.clone()));
            } else if BOOL_FLAGS.contains(&x.as_str()) {
                r.flags.push(x.clone());
            } else if x.starts_with("--") {
                return Err(format!("unknown flag {x}"));
            } else {
                r.pos.push(x.clone());
            }
        }
        Ok(r)
    }

    fn val(&self, k: &str) -> Option<&str> {
        self.vals
            .iter()
            .rev()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }

    fn flag(&self, k: &str) -> bool {
        self.flags.iter().any(|f| f == k)
    }
}

fn env_var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

fn default_machine() -> String {
    env_var("FLYNNOS_MACHINE").unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            "mac"
        } else {
            "arcade"
        }
        .into()
    })
}

fn default_state_dir() -> Option<PathBuf> {
    if let Some(d) = env_var("FLYNNOS_STATE_DIR") {
        return Some(PathBuf::from(d));
    }
    if flynnos_platform::paths::running_as_root() {
        return Some(PathBuf::from("/var/lib/flynnos-config"));
    }
    if let Some(x) = env_var("XDG_STATE_HOME") {
        return Some(PathBuf::from(x).join("flynnos/config"));
    }
    env_var("HOME").map(|h| PathBuf::from(h).join(".local/state/flynnos/config"))
}

fn build_env(a: &Args) -> Result<Env, String> {
    let master = a
        .val("--config")
        .map(PathBuf::from)
        .or_else(portal_live::config::default_path)
        .ok_or("cannot find flynnos.toml: give --config FILE")?;
    let state_dir = a
        .val("--state-dir")
        .map(PathBuf::from)
        .or_else(default_state_dir)
        .ok_or("cannot find a state dir: give --state-dir DIR")?;
    let flynnosd = a
        .val("--flynnosd-target")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            flynnos_platform::paths::current(&flynnos_platform::paths::Overrides::default())
                .map(|d| flynnos_platform::paths::config_file(&d.config))
                .unwrap_or_else(|_| PathBuf::from("/etc/flynnos/flynnosd.toml"))
        });
    let portal = a
        .val("--portal-target")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            master
                .parent()
                .unwrap_or(std::path::Path::new("."))
                .join("portal.toml")
        });
    Ok(Env {
        master,
        state_dir,
        targets: Targets { flynnosd, portal },
        machine: a
            .val("--machine")
            .map_or_else(default_machine, String::from),
        author: env_var("FLYNNOS_AUTHOR")
            .or_else(|| env_var("USER"))
            .unwrap_or_else(|| "unknown".into()),
    })
}

fn load(env: &Env) -> Result<Config, String> {
    let text = std::fs::read_to_string(&env.master)
        .map_err(|e| format!("cannot read {}: {e}", env.master.display()))?;
    Config::parse(&text).map_err(|e| e.to_string())
}

pub fn main(args: &[String]) -> ExitCode {
    match run(args) {
        Ok(code) => ExitCode::from(code),
        Err((code, msg)) => {
            eprintln!("flynnos: {msg}");
            ExitCode::from(code)
        }
    }
}

type Res = Result<u8, (u8, String)>;

fn run(args: &[String]) -> Res {
    let a = Args::parse(args).map_err(|e| (2, e))?;
    let cmd: Vec<&str> = a.pos.iter().map(String::as_str).collect();
    match cmd.as_slice() {
        [] | ["help"] => {
            print!("{USAGE}");
            Ok(0)
        }
        ["version"] => {
            println!("flynnos {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        ["check"] => {
            let env = build_env(&a).map_err(|e| (2, e))?;
            load(&env)
                .and_then(|c| c.check().map_err(|e| e.to_string()))
                .map_err(|e| (1, e))?;
            println!("flynnos.toml is fine");
            Ok(0)
        }
        ["show"] => {
            let env = build_env(&a).map_err(|e| (2, e))?;
            let r = load(&env)
                .and_then(|c| c.resolve(&env.machine).map_err(|e| e.to_string()))
                .map_err(|e| (1, e))?;
            for c in r.components {
                println!("# --- {}.toml ---\n{}", c.name, c.text);
            }
            Ok(0)
        }
        ["bridge", "doctor"] => {
            let home = env_var("HOME").ok_or((2, "HOME is not set".to_string()))?;
            let (text, code) = crate::bridge::doctor(std::path::Path::new(&home), a.flag("--live"));
            print!("{text}");
            Ok(code)
        }
        ["apply"] => change(&a, None),
        ["rollback"] => change(&a, Some(None)),
        ["rollback", n] => {
            let n = n
                .parse()
                .map_err(|_| (2, format!("`{n}` is not a generation number")))?;
            change(&a, Some(Some(n)))
        }
        ["gen", "list"] => {
            let env = build_env(&a).map_err(|e| (2, e))?;
            let s = Store::new(&env.state_dir);
            let cur = s.current();
            for n in s.list() {
                let g = s.load(n).map_err(|e| (1, e))?;
                println!(
                    "{:>4}  {}  {:<8} {} {}  {}{}{}",
                    n,
                    store::iso(g.at),
                    g.kind,
                    g.machine,
                    g.author,
                    g.why,
                    if Some(n) == cur { "  (current)" } else { "" },
                    if s.is_kept(n) { "  (kept)" } else { "" },
                );
            }
            Ok(0)
        }
        ["gen", "show", n] => {
            let env = build_env(&a).map_err(|e| (2, e))?;
            let n: u32 = n
                .parse()
                .map_err(|_| (2, format!("`{n}` is not a generation number")))?;
            let g = Store::new(&env.state_dir).load(n).map_err(|e| (1, e))?;
            println!(
                "generation {}  {}  {}\nmachine {}  author {}  why: {}\nparent {:?}  rollback_of {:?}  plan {}",
                g.number,
                store::iso(g.at),
                g.kind,
                g.machine,
                g.author,
                g.why,
                g.parent,
                g.rollback_of,
                g.plan_hash
            );
            for (name, text) in g.files {
                println!("\n# --- {name}.toml ---\n{text}");
            }
            Ok(0)
        }
        ["keep"] => {
            let env = build_env(&a).map_err(|e| (2, e))?;
            let n = apply::keep(&env, store::now()).map_err(|e| (1, e.to_string()))?;
            println!("kept generation {n}");
            Ok(0)
        }
        ["revert-due"] => {
            let env = build_env(&a).map_err(|e| (2, e))?;
            match apply::revert_due(&env, store::now()).map_err(|e| (1, e.to_string()))? {
                Some(n) => println!("the --try ran out: went back, recorded as generation {n}"),
                None => println!("nothing to revert"),
            }
            Ok(0)
        }
        ["revert-now"] => {
            let env = build_env(&a).map_err(|e| (2, e))?;
            match apply::revert_now(&env, store::now()).map_err(|e| (1, e.to_string()))? {
                Some(n) => println!("the --try is aborted: went back, recorded as generation {n}"),
                None => println!("there is no --try waiting"),
            }
            Ok(0)
        }
        ["try-watch"] => {
            // Never gives up while a try is waiting: a busy lock or a failed
            // attempt is retried, so one bad moment cannot drop the deadman.
            let env = build_env(&a).map_err(|e| (2, e))?;
            let s = Store::new(&env.state_dir);
            while s.pending().is_some() {
                match apply::revert_due(&env, store::now()) {
                    Ok(Some(_)) => break,
                    Ok(None) => {}
                    Err(e) => eprintln!("flynnos: try-watch: {e}; will retry"),
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            Ok(0)
        }
        ["migrate"] => migrate_cmd(&a),
        other => Err((
            2,
            format!("unknown command `{}` (try `flynnos help`)", other.join(" ")),
        )),
    }
}

fn migrate_cmd(a: &Args) -> Res {
    let read = |explicit: Option<&str>,
                default: Option<PathBuf>|
     -> Result<Option<String>, (u8, String)> {
        match (explicit, default) {
            (Some(p), _) => std::fs::read_to_string(p)
                .map(Some)
                .map_err(|e| (1, format!("cannot read {p}: {e}"))),
            (None, Some(d)) => Ok(std::fs::read_to_string(d).ok()),
            (None, None) => Ok(None),
        }
    };
    let flynnosd_default =
        flynnos_platform::paths::current(&flynnos_platform::paths::Overrides::default())
            .ok()
            .map(|d| flynnos_platform::paths::config_file(&d.config));
    let src = Sources {
        flynnosd: read(a.val("--flynnosd"), flynnosd_default)?,
        portal: read(a.val("--portal"), portal_live::config::default_path())?,
    };
    let text = migrate::migrate(&src).map_err(|e| (1, e.to_string()))?;
    match a.val("--out") {
        None => print!("{text}"),
        Some(p) => {
            if std::path::Path::new(p).exists() && !a.flag("--force") {
                return Err((1, format!("{p} exists; use --force to replace it")));
            }
            store::write_atomic(std::path::Path::new(p), text.as_bytes(), 0o600)
                .map_err(|e| (1, e))?;
            println!("wrote {p}; preview what it would generate with `flynnos apply --dry-run`");
        }
    }
    Ok(0)
}

/// `apply` (`target` None) or `rollback` (`Some(n)`).
fn change(a: &Args, target: Option<Option<u32>>) -> Res {
    let env = build_env(a).map_err(|e| (2, e))?;
    let plan = match target {
        None => apply::preview(&env),
        Some(n) => apply::preview_rollback(&env, n),
    }
    .map_err(|e| (1, e.to_string()))?;
    print!("{}", plan.render());
    if a.flag("--dry-run") {
        return Ok(0);
    }
    let try_secs = match a.val("--try") {
        Some(s) => Some(
            s.parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or((2, "--try needs a number of seconds".to_string()))?,
        ),
        None => None,
    };
    let mut approved = a.flag("--yes");
    if !approved && plan.changed() {
        if !std::io::stdin().is_terminal() {
            return Err((
                2,
                "not applied: this is not a terminal, so there is nobody to ask; look at the preview and run again with --yes".into(),
            ));
        }
        print!(
            "{} [y/N] ",
            if plan.needs_yes() {
                "Some lines need your yes. Apply anyway?"
            } else {
                "Apply?"
            }
        );
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        approved = matches!(line.trim(), "y" | "Y" | "yes");
        if !approved {
            println!("not applied");
            return Ok(1);
        }
    }
    let opts = Opts {
        why: a.val("--why").unwrap_or_default().to_string(),
        approved,
        expect: Some(a.val("--expect").map_or(plan.hash.clone(), String::from)),
        try_secs,
        now: store::now(),
    };
    let out = match target {
        None => apply::apply(&env, &opts),
        Some(n) => apply::rollback(&env, n, &opts),
    }
    .map_err(|e| (1, e.to_string()))?;
    match out.generation {
        None => println!("nothing to do"),
        Some(n) => {
            for p in &out.written {
                println!("wrote {}", p.display());
            }
            for p in &out.saved {
                println!("kept a copy of what was replaced at {}", p.display());
            }
            println!("recorded generation {n}");
        }
    }
    if let Some(d) = out.try_deadline {
        spawn_watcher(&env);
        println!(
            "--try: this goes back by itself at {} unless you run `flynnos keep`",
            store::iso(d)
        );
    }
    Ok(0)
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|d| PathBuf::from(d).join(name))
        .find(|p| p.is_file())
}

/// The deadman: a detached `flynnos try-watch` that survives the ssh session.
/// It runs under `setsid` where the box has it (its own session, so a hangup
/// never reaches it) and in its own process group otherwise. Boot or a timer
/// running `flynnos revert-due` covers a reboot (scripts/flynnos-revert-due.*).
fn spawn_watcher(env: &Env) {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("flynnos: cannot start the watcher; run `flynnos revert-due` from a timer");
        return;
    };
    let mut c = match which("setsid") {
        Some(setsid) => {
            let mut c = std::process::Command::new(setsid);
            c.arg(&exe);
            c
        }
        None => std::process::Command::new(&exe),
    };
    c.arg("try-watch")
        .arg("--config")
        .arg(&env.master)
        .arg("--state-dir")
        .arg(&env.state_dir)
        .arg("--machine")
        .arg(&env.machine)
        .arg("--flynnosd-target")
        .arg(&env.targets.flynnosd)
        .arg("--portal-target")
        .arg(&env.targets.portal)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0);
    if c.spawn().is_err() {
        eprintln!("flynnos: cannot start the watcher; run `flynnos revert-due` from a timer");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gem::{COMMANDS, FLAGS, KEYS};

    #[test]
    fn gem_commands_match_usage_and_dispatch() {
        for (name, synopsis, _) in COMMANDS {
            assert!(synopsis.starts_with(name), "{name}");
            if !matches!(*name, "try-watch" | "gen list" | "gen show") {
                assert!(USAGE.contains(name), "{name} missing from USAGE");
            }
        }
        assert!(USAGE.contains("gen list | gen show N"));
        // every command in the list is accepted by the dispatcher (not "unknown")
        for (name, _, _) in COMMANDS {
            if *name == "migrate" {
                continue;
            }
            let mut args: Vec<String> = name.split(' ').map(String::from).collect();
            if *name == "gen show" {
                args.push("1".into());
            }
            let r = run(&[
                args,
                vec![
                    "--config".into(),
                    "/nonexistent/x".into(),
                    "--state-dir".into(),
                    "/nonexistent/s".into(),
                ],
            ]
            .concat());
            if let Err((_, m)) = r {
                assert!(!m.starts_with("unknown command"), "{name}: {m}");
            }
        }
    }

    #[test]
    fn gem_flags_match_the_parser() {
        let mut parsed: Vec<String> = VALUE_FLAGS
            .iter()
            .chain(BOOL_FLAGS)
            .map(|s| (*s).to_string())
            .collect();
        let mut listed: Vec<String> = FLAGS.iter().map(|(f, _)| (*f).to_string()).collect();
        parsed.sort();
        listed.sort();
        assert_eq!(parsed, listed);
        for (f, what) in FLAGS {
            // value flags say what they take (`FILE: ...`), boolean ones start with `:`
            assert_eq!(what.starts_with(':'), BOOL_FLAGS.contains(f), "{f}");
        }
    }

    #[test]
    fn gem_keys_are_the_sections_the_parser_knows() {
        let text = "schema = 1\n[home]\ntime_zone = \"UTC\"\n[service]\n[[device]]\nid = \"a\"\nplugin = \"linux-host\"\n[device.ssh]\nhost = \"a.example\"\n[connectors.arcade]\nhost = \"a\"\n[portal.terminal]\nhost = \"a\"\n[machine.x]\nruns = [\"portal\"]\n";
        Config::parse(text).unwrap().check().unwrap();
        for (k, _) in KEYS {
            let top = k.split('.').next().unwrap();
            assert!(
                [
                    "schema",
                    "home",
                    "service",
                    "device",
                    "connectors",
                    "portal",
                    "copy",
                    "machine"
                ]
                .contains(&top),
                "{k}"
            );
        }
    }
}
