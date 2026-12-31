//! The `flynnos` command line.

use crate::apply::{self, Env, Opts, Targets};
use crate::migrate::{self, MigrateJob, Sources};
use crate::model::Config;
use crate::record::{OwnerSocket, Recorder};
use crate::store::{self, Store};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

pub const USAGE: &str = "\
flynnos: the one environment file (flynnos.toml)

  flynnos check
  flynnos show [--machine NAME]
  flynnos apply [--dry-run] [--yes] [--try SECS] [--expect HASH] [--why TEXT] [--restart]
                [--unrecorded] [--ledger-data DIR]
  flynnos rollback [N] [--yes] [--try SECS] [--why TEXT] [--restart] [--unrecorded] [--ledger-data DIR]
  flynnos gen list | gen show N
  flynnos keep | revert-due | revert-now
  flynnos bridge doctor [--live]
  flynnos bridge keyline DOOR PUBKEY-FILE [--from LIST] [--expires YYYY-MM-DD] [--worker] [--no-limits]
                         [--read-only true|false] [--allow-tools LIST] [--allow-ops LIST]
                         [--limit OP:name=value:...]... [--exe PATH] [--data FILE]
  flynnos migrate [--flynnosd FILE] [--out FILE] [--force]
  flynnos config migrate [--flynnosd FILE] [--out FILE] [--why TEXT] [--undo] [--dry-run]
                         [--unrecorded] [--ledger-data DIR]
  flynnos gem [NAME [PART]] | gem find WORDS | gem list [SECTION]
  flynnos version | help

  --config FILE  --machine NAME  --state-dir DIR
  --flynnosd-target FILE
";

const VALUE_FLAGS: &[&str] = &[
    "--config",
    "--machine",
    "--state-dir",
    "--flynnosd-target",
    "--try",
    "--expect",
    "--why",
    "--flynnosd",
    "--out",
    "--ledger-data",
    "--from",
    "--expires",
    "--read-only",
    "--allow-tools",
    "--allow-ops",
    "--limit",
    "--exe",
    "--data",
];
const BOOL_FLAGS: &[&str] = &[
    "--dry-run",
    "--yes",
    "--force",
    "--live",
    "--restart",
    "--unrecorded",
    "--undo",
    "--worker",
    "--no-limits",
];

#[derive(Debug, Default)]
struct Args {
    pos: Vec<String>,
    vals: Vec<(String, String)>,
    flags: Vec<String>,
    /// `--help` or `-h` was given.
    help: bool,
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
            } else if x == "--help" || x == "-h" {
                r.help = true;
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

/// As root on Linux (ARCADE) the master lives beside flynnosd.toml, in the
/// config dir (/etc/flynnos); anyone else keeps the per-user default.
fn root_master() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") || !flynnos_platform::paths::running_as_root() {
        return None;
    }
    flynnos_platform::paths::current(&flynnos_platform::paths::Overrides::default())
        .ok()
        .map(|d| d.config.join("flynnos.toml"))
}

/// Where the master lives by default: `$XDG_CONFIG_HOME/flynnos/flynnos.toml`,
/// else `~/.config/flynnos/flynnos.toml` (the same on macOS: one file for
/// every machine, F-017). `$FLYNNOS_CONFIG` is looked at before this.
fn default_master() -> Option<PathBuf> {
    if let Some(x) = env_var("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(x).join("flynnos/flynnos.toml"));
    }
    Some(PathBuf::from(env_var("HOME")?).join(".config/flynnos/flynnos.toml"))
}

/// Who is changing things. As root the name comes from the kernel's login
/// uid, never from an environment variable (see `record::resolve_author`).
fn author() -> Result<String, String> {
    let is_root = flynnos_platform::paths::running_as_root();
    let loginuid = std::fs::read_to_string("/proc/self/loginuid")
        .ok()
        .and_then(|t| t.trim().parse::<u32>().ok());
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    crate::record::resolve_author(
        is_root,
        loginuid,
        &passwd,
        env_var("SUDO_UID").as_deref(),
        env_var("SUDO_USER").as_deref(),
        env_var("FLYNNOS_AUTHOR").as_deref(),
        env_var("USER").as_deref(),
    )
}

fn is_root_linux() -> bool {
    cfg!(target_os = "linux") && flynnos_platform::paths::running_as_root()
}

/// The ledger's data dir for recording: `--ledger-data`, else the running
/// service's own setting (read from the file it runs on now), else the default.
fn ledger_data(a: &Args, flynnosd_file: &std::path::Path) -> Option<PathBuf> {
    if let Some(d) = a.val("--ledger-data") {
        return Some(PathBuf::from(d));
    }
    let from_file = std::fs::read_to_string(flynnosd_file)
        .ok()
        .and_then(|t| t.parse::<crate::model::Table>().ok())
        .and_then(|t| t.get("data_dir")?.as_str().map(PathBuf::from));
    from_file.or_else(|| {
        flynnos_platform::paths::current(&flynnos_platform::paths::Overrides::default())
            .ok()
            .map(|d| d.data)
    })
}

/// Whether this run must be recorded: as root on Linux, or when any file it
/// touches is under /etc/flynnos (RL-47).
fn must_record(env: &Env) -> bool {
    crate::record::recording_required(is_root_linux(), &[&env.master, &env.targets.flynnosd])
}

/// The recorder for a change, or none when recording is not required or
/// `--unrecorded` is allowed (bootstrap only: the ledger service is not up,
/// and `--yes` is given). The reason then says UNRECORDED.
fn recorder(
    a: &Args,
    env: &Env,
    why: &mut String,
) -> Result<Option<Arc<dyn Recorder>>, (u8, String)> {
    if !must_record(env) {
        return Ok(None);
    }
    let data = ledger_data(a, &env.targets.flynnosd).ok_or((
        2,
        "cannot find the ledger's data dir: give --ledger-data DIR".to_string(),
    ))?;
    if a.flag("--unrecorded") {
        crate::record::check_unrecorded_allowed(&data, a.flag("--yes")).map_err(|e| (2, e))?;
        *why = crate::record::unrecorded_why(why);
        return Ok(None);
    }
    Ok(Some(Arc::new(OwnerSocket::new(data))))
}

/// The recorder the way back uses (revert-now, the deadman, keep).
fn revert_recorder(a: &Args, env: &Env) -> Option<Arc<dyn Recorder>> {
    if !must_record(env) {
        return None;
    }
    ledger_data(a, &env.targets.flynnosd)
        .map(|d| Arc::new(OwnerSocket::new(d)) as Arc<dyn Recorder>)
}

/// For commands that change things: who is changing must be known.
fn build_env_w(a: &Args) -> Result<Env, String> {
    build_env_with(a, true)
}

/// For commands that only read: a missing login uid does not matter.
fn build_env(a: &Args) -> Result<Env, String> {
    build_env_with(a, false)
}

fn build_env_with(a: &Args, strict: bool) -> Result<Env, String> {
    let master = a
        .val("--config")
        .map(PathBuf::from)
        .or_else(|| env_var("FLYNNOS_CONFIG").map(PathBuf::from))
        .or_else(root_master)
        .or_else(default_master)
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
    Ok(Env {
        restart: apply::restart_after_revert,
        master,
        state_dir,
        targets: Targets { flynnosd },
        machine: a
            .val("--machine")
            .map_or_else(default_machine, String::from),
        author: match author() {
            Ok(n) => n,
            Err(e) if strict => return Err(e),
            Err(_) => "unknown".into(),
        },
    })
}

/// Say on stderr which sections of `flynnos.toml` are no longer used.
fn print_notes(c: &Config) {
    for n in c.notes() {
        eprintln!("flynnos: note: {n}");
    }
}

fn load(env: &Env) -> Result<Config, String> {
    let text = std::fs::read_to_string(&env.master)
        .map_err(|e| format!("cannot read {}: {e}", env.master.display()))?;
    Config::parse(&text).map_err(|e| e.to_string())
}

/// The key limits from the generated flynnosd.toml (`--flynnosd-target`, else
/// the default place), or `None` when it cannot be read or does not parse.
fn key_limits(a: &Args) -> Result<crate::keys::Policy, String> {
    let file = a
        .val("--flynnosd-target")
        .map(PathBuf::from)
        .or_else(|| {
            flynnos_platform::paths::current(&flynnos_platform::paths::Overrides::default())
                .ok()
                .map(|d| flynnos_platform::paths::config_file(&d.config))
        })
        .ok_or("cannot find flynnosd.toml: give --flynnosd-target FILE")?;
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    flynnosd::config::Config::parse(&text)
        .map(|c| crate::keys::Policy::from_config(&c))
        .map_err(|e| format!("{} does not parse: {e}", file.display()))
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
    // the manual takes its own words (`gem find --port` is not a flag of ours)
    if args.first().map(String::as_str) == Some("gem") {
        return Ok(crate::gem_term::run(&args[1..]));
    }
    let a = Args::parse(args).map_err(|e| (2, e))?;
    // asking for help never runs the command it is asked about
    let cmd: Vec<&str> = if a.help {
        Vec::new()
    } else {
        a.pos.iter().map(String::as_str).collect()
    };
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
            let c = load(&env).map_err(|e| (1, e))?;
            c.check().map_err(|e| (1, e.to_string()))?;
            print_notes(&c);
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
            let limits = key_limits(&a);
            let (text, code) = crate::bridge::doctor_with(
                std::path::Path::new(&home),
                a.flag("--live"),
                Some(&limits),
            );
            print!("{text}");
            Ok(code)
        }
        ["bridge", "keyline"] | ["bridge", "keyline", _] => Err((
            2,
            "usage: flynnos bridge keyline DOOR PUBKEY-FILE [--from LIST] [--expires YYYY-MM-DD] [--worker] [--no-limits]".to_string(),
        )),
        ["bridge", "keyline", door, file] => {
            let pubkey = std::fs::read_to_string(file)
                .map_err(|e| (2, format!("cannot read {file}: {e}")))?;
            // no silent default policy: either the real limits, or --no-limits
            let limits = if a.flag("--no-limits") {
                crate::keys::Policy::default()
            } else {
                key_limits(&a).map_err(|e| {
                    (
                        1,
                        format!(
                            "the key limits could not be read ({e}); fix that, or give --no-limits and --from (and --expires for a worker key) yourself"
                        ),
                    )
                })?
            };
            let door = crate::keys::Door {
                name: (*door).to_string(),
                read_only: match a.val("--read-only") {
                    None => None,
                    Some("true") => Some(true),
                    Some("false") => Some(false),
                    Some(_) => return Err((2, "--read-only takes true or false".into())),
                },
                allow_tools: a.val("--allow-tools").map(String::from),
                allow_ops: a.val("--allow-ops").map(String::from),
                limits: a
                    .vals
                    .iter()
                    .filter(|(n, _)| n == "--limit")
                    .map(|(_, v)| v.clone())
                    .collect(),
                exe: a.val("--exe").map(String::from),
                data: a.val("--data").map(String::from),
                from: a
                    .val("--from")
                    .map(|l| {
                        l.split(',')
                            .map(|p| p.trim().to_string())
                            .filter(|p| !p.is_empty())
                            .collect()
                    })
                    .unwrap_or_default(),
                expires: a.val("--expires").map(String::from),
                worker: a.flag("--worker"),
            };
            let (line, notes) =
                crate::keys::keyline(&door, &pubkey, &limits).map_err(|e| (1, e))?;
            for n in notes {
                eprintln!("# {n}");
            }
            println!("{line}");
            Ok(0)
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
            let env = build_env_w(&a).map_err(|e| (2, e))?;
            let n = apply::keep_with(&env, store::now(), revert_recorder(&a, &env))
                .map_err(|e| (1, e.to_string()))?;
            println!("kept generation {n}");
            Ok(0)
        }
        ["revert-due"] => {
            let env = build_env_w(&a).map_err(|e| (2, e))?;
            match apply::revert_due_with(&env, store::now(), revert_recorder(&a, &env))
                .map_err(|e| (1, e.to_string()))?
            {
                Some(n) => println!("the --try ran out: went back, recorded as generation {n}"),
                None => println!("nothing to revert"),
            }
            Ok(0)
        }
        ["revert-now"] => {
            let env = build_env_w(&a).map_err(|e| (2, e))?;
            match apply::revert_now_with(&env, store::now(), revert_recorder(&a, &env))
                .map_err(|e| (1, e.to_string()))?
            {
                Some(n) => println!("the --try is aborted: went back, recorded as generation {n}"),
                None => println!("there is no --try waiting"),
            }
            Ok(0)
        }
        ["try-watch"] => {
            // Never gives up while a try is waiting: a busy lock or a failed
            // attempt is retried, so one bad moment cannot drop the deadman.
            let env = build_env_w(&a).map_err(|e| (2, e))?;
            let s = Store::new(&env.state_dir);
            while s.pending().is_some() {
                match apply::revert_due_with(&env, store::now(), revert_recorder(&a, &env)) {
                    Ok(Some(_)) => break,
                    Ok(None) => {}
                    Err(e) => eprintln!("flynnos: try-watch: {e}; will retry"),
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            Ok(0)
        }
        ["migrate"] => migrate_cmd(&a),
        ["config", "migrate"] => config_migrate_cmd(&a),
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
    };
    let text = migrate::migrate(&src).map_err(|e| (1, e.to_string()))?;
    match a.val("--out") {
        None => print!("{text}"),
        Some(p) => {
            if std::path::Path::new(p).starts_with("/etc/flynnos") {
                return Err((
                    1,
                    "this writes into /etc/flynnos: use `flynnos config migrate` there (it keeps the old file and is recorded in the ledger)".into(),
                ));
            }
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
    let env = build_env_w(a).map_err(|e| (2, e))?;
    let plan = match target {
        None => apply::preview(&env),
        Some(n) => apply::preview_rollback(&env, n),
    }
    .map_err(|e| (1, e.to_string()))?;
    if target.is_none()
        && let Ok(c) = load(&env)
    {
        print_notes(&c);
    }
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
    let mut why = a.val("--why").unwrap_or_default().to_string();
    let recorder = recorder(a, &env, &mut why)?;
    let opts = Opts {
        why,
        approved,
        expect: Some(a.val("--expect").map_or(plan.hash.clone(), String::from)),
        try_secs,
        now: store::now(),
        recorder,
        record_after: false,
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
            if let Some(id) = &out.record_id {
                println!("ledger record {id}");
            }
        }
    }
    // before any restart: a trial setup that will not start must still go back
    if out.try_deadline.is_some() {
        spawn_watcher(&env);
    }
    if a.flag("--restart") {
        for unit in apply::units_to_restart(&out.written, &env.targets) {
            match std::process::Command::new("systemctl")
                .args(["try-restart", unit])
                .status()
            {
                Ok(s) if s.success() => println!("restarted {unit}"),
                other => {
                    return Err((
                        1,
                        format!(
                            "the change is applied but {unit} did not restart ({other:?}); check: journalctl -u {unit}"
                        ),
                    ));
                }
            }
        }
    }
    if let Some(d) = out.try_deadline {
        println!(
            "--try: this goes back by itself at {} unless you run `flynnos keep`",
            store::iso(d)
        );
    }
    Ok(0)
}

/// `flynnos config migrate`: flynnos.toml from the live flynnosd.toml, the
/// old file kept; `--undo` puts it all back.
fn config_migrate_cmd(a: &Args) -> Res {
    let env = build_env_w(a).map_err(|e| (2, e))?;
    let flynnosd = a
        .val("--flynnosd")
        .map(PathBuf::from)
        .unwrap_or_else(|| env.targets.flynnosd.clone());
    let master = a
        .val("--out")
        .map(PathBuf::from)
        .unwrap_or_else(|| env.master.clone());
    let mut why = a.val("--why").unwrap_or_default().to_string();
    let undo = a.flag("--undo");
    if a.flag("--dry-run") && undo {
        let job = MigrateJob {
            flynnosd: &flynnosd,
            master: &master,
            machine: &env.machine,
            author: &env.author,
            why: &why,
            recorder: None,
        };
        for l in migrate::undo_plan(&job).map_err(|e| (1, e))? {
            println!("{l}");
        }
        println!("dry run: nothing was changed");
        return Ok(0);
    }
    if a.flag("--dry-run") && !undo {
        let old = std::fs::read_to_string(&flynnosd)
            .map_err(|e| (1, format!("cannot read {}: {e}", flynnosd.display())))?;
        let text = migrate::migrate_for(
            &Sources {
                flynnosd: Some(old.clone()),
            },
            Some(&env.machine),
        )
        .map_err(|e| (1, e.to_string()))?;
        migrate::verify_round_trip(&old, &text, &env.machine).map_err(|e| (1, e.to_string()))?;
        print!("{text}");
        println!(
            "# round trip checked: this generates the same flynnosd.toml; nothing was written"
        );
        return Ok(0);
    }
    let rec = recorder(a, &env, &mut why)?;
    let job = MigrateJob {
        flynnosd: &flynnosd,
        master: &master,
        machine: &env.machine,
        author: &env.author,
        why: &why,
        recorder: rec.as_deref(),
    };
    if undo {
        migrate::undo(&job).map_err(|e| (1, e))?;
        println!(
            "undone: {} is back as it was before the migration; {} is set aside as {}",
            flynnosd.display(),
            master.display(),
            migrate::undone_path(&master).display()
        );
        println!(
            "flynnosd is still running its old setup: run `sudo systemctl restart flynnosd` if the file changed"
        );
    } else {
        migrate::install(&job).map_err(|e| (1, e))?;
        println!(
            "wrote {}; {} is untouched (a copy is kept as {}). Next: `flynnos apply --dry-run` should show no changes",
            master.display(),
            flynnosd.display(),
            migrate::pre_migrate_path(&flynnosd).display()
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
            if matches!(*name, "migrate" | "config migrate") {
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
        let text = "schema = 1\n[home]\ntime_zone = \"UTC\"\n[service]\n[[device]]\nid = \"a\"\nplugin = \"linux-host\"\n[device.ssh]\nhost = \"a.example\"\n[machine.x]\nruns = [\"flynnosd\"]\n";
        Config::parse(text).unwrap().check().unwrap();
        for (k, _) in KEYS {
            let top = k.split('.').next().unwrap();
            assert!(
                ["schema", "home", "service", "device", "plugin", "machine"].contains(&top),
                "{k}"
            );
        }
    }
}
