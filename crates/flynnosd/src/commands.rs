//! The commands behind `flynnosd <command>`.

use crate::archive;
use crate::cli::{self, Cli, Command, USAGE};
use crate::config::{self, Config};
use crate::daemon;
use crate::health;
use crate::logging;
use crate::store;
use flynnos_platform::lock::LOCK_FILE;
use flynnos_platform::paths::{self, Dirs};
use flynnos_platform::service::{self, DEFAULT_SERVICE_USER, ServiceSpec};
use flynnos_platform::{DataLock, LockError};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// Everything resolved from flags, environment and the config file.
pub struct Ctx {
    pub dirs: Dirs,
    pub config_file: PathBuf,
    pub config: Config,
    /// The data dir came from `--data-dir` or `FLYNNOS_DATA_DIR`, not a default.
    pub data_explicit: bool,
}

/// The config file `install` writes for the system service on Linux.
const SYSTEM_CONFIG: &str = "/etc/flynnos/flynnosd.toml";
/// The system service's default data dir on Linux, used only when the
/// installed unit cannot be read.
const SYSTEM_DATA_DIR: &str = "/var/lib/flynnos";

/// With no `--config`, `FLYNNOS_CONFIG` or config dir given: the per-user
/// default config file if it exists, else the system config if that exists,
/// else the per-user default (which `install` then creates). Returns the file
/// and whether it is the system one. Sea FT-220: `sudo -u flynnos flynnosd
/// grants set-pin` read the service user's empty XDG dirs, not the config the
/// service runs with.
fn pick_config_file(
    user_file: PathBuf,
    system_file: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> (PathBuf, bool) {
    if !exists(&user_file) && user_file != system_file && exists(system_file) {
        (system_file.to_path_buf(), true)
    } else {
        (user_file, false)
    }
}

/// Whether the config was named by `--config`, `FLYNNOS_CONFIG`,
/// `--config-dir` or `FLYNNOS_CONFIG_DIR`; if so there is no system fallback.
fn config_given(file: bool, dir_flag: bool, dir_env: bool) -> bool {
    file || dir_flag || dir_env
}

/// The data dir: `--data-dir` / `FLYNNOS_DATA_DIR` (`explicit`, already in
/// `current`) beat the config's `data_dir`, which beats what the installed
/// service uses (only when the system config is in use), which beats the
/// system default, which beats the OS default (`current`).
fn pick_data_dir(
    current: PathBuf,
    explicit: bool,
    config_dir: Option<&Path>,
    from_system: bool,
    installed: Option<PathBuf>,
) -> PathBuf {
    if explicit {
        current
    } else if let Some(d) = config_dir {
        d.to_path_buf()
    } else if from_system {
        installed.unwrap_or_else(|| PathBuf::from(SYSTEM_DATA_DIR))
    } else {
        current
    }
}

/// Flags beat environment beats config file beats the OS default, for the data dir.
pub fn context(cli: &Cli) -> Result<Ctx, String> {
    context_with_home(cli, None)
}

/// [`context`], with the home directory named (`flynnosd owner` under sudo
/// on macOS, where `$HOME` may be root's).
pub fn context_with_home(cli: &Cli, home: Option<PathBuf>) -> Result<Ctx, String> {
    let mut dirs = match home {
        None => paths::current(&cli.overrides),
        Some(h) => {
            let var = |k: &str| std::env::var(k).ok();
            paths::resolve(
                paths::Os::current().map_err(|e| e.to_string())?,
                &paths::Env {
                    var: &var,
                    home: Some(h),
                    is_root: false,
                },
                &cli.overrides,
            )
        }
    }
    .map_err(|e| e.to_string())?;
    let env_config_file = std::env::var_os("FLYNNOS_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let env_config_dir = std::env::var_os("FLYNNOS_CONFIG_DIR").is_some_and(|v| !v.is_empty());
    let explicit_config = cli.config.clone().or(env_config_file);
    let user_file = paths::config_file(&dirs.config);
    let config_explicit = config_given(
        explicit_config.is_some(),
        cli.overrides.config.is_some(),
        env_config_dir,
    );
    let (config_file, from_system) = match explicit_config {
        Some(f) => (f, false),
        None if config_explicit || !cfg!(target_os = "linux") => (user_file, false),
        None => pick_config_file(user_file, Path::new(SYSTEM_CONFIG), &|p| p.is_file()),
    };
    let config =
        Config::load(&config_file).map_err(|e| format!("{}: {e}", config_file.display()))?;
    let env_data = std::env::var_os("FLYNNOS_DATA_DIR").is_some_and(|v| !v.is_empty());
    let data_explicit = cli.overrides.data.is_some() || env_data;
    let installed = if from_system && !data_explicit && config.data_dir.is_none() {
        service::installed_data_dir()
    } else {
        None
    };
    dirs.data = pick_data_dir(
        dirs.data,
        data_explicit,
        config.data_dir.as_deref(),
        from_system,
        installed,
    );
    Ok(Ctx {
        dirs,
        config_file,
        config,
        data_explicit,
    })
}

/// Exit codes: 0 ok, 1 failed, 2 usage, 3 `status` found nothing running.
pub fn main(args: &[String]) -> ExitCode {
    let cli = match cli::parse(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("flynnosd: {e}");
            return ExitCode::from(2);
        }
    };
    match dispatch(&cli) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            if matches!(cli.command, Command::Run) {
                logging::error(&e, &[]);
            } else {
                eprintln!("flynnosd: {e}");
            }
            ExitCode::from(1)
        }
    }
}

fn dispatch(cli: &Cli) -> Result<u8, String> {
    match &cli.command {
        Command::Help => {
            print!("{USAGE}");
            Ok(0)
        }
        Command::Version => {
            println!("flynnosd {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Command::Run => {
            let ctx = context(cli)?;
            trim_memory(&ctx.config.memory);
            daemon::run(&ctx)?;
            Ok(0)
        }
        Command::Paths => {
            let ctx = context(cli)?;
            println!("config_file={}", ctx.config_file.display());
            println!("config_dir={}", ctx.dirs.config.display());
            println!("data_dir={}", ctx.dirs.data.display());
            println!("log_dir={}", ctx.dirs.log.display());
            println!("time_zone={}", ctx.config.time_zone);
            Ok(0)
        }
        Command::CheckConfig => {
            // The same resolution and parser `run` uses (`context`), nothing
            // else started; an error is the text `run` would print.
            let ctx = context(cli)?;
            println!("ok: {}", ctx.config_file.display());
            for why in &ctx.config.inbox.ignored {
                println!("warning: devices.inbox {why}; it is ignored");
            }
            Ok(0)
        }
        Command::Verify => crate::verify::run(&context(cli)?),
        Command::Install { user, start } => install(&context(cli)?, user.as_deref(), *start),
        Command::Uninstall => {
            let msg = service::uninstall().map_err(|e| e.to_string())?;
            println!("{msg}");
            Ok(0)
        }
        Command::Status => status(&context(cli)?),
        Command::Export {
            file,
            despite_checkpoints,
        } => export(&context(cli)?, file, *despite_checkpoints),
        Command::Import { file, sha256 } => import(&context(cli)?, file, sha256.as_deref()),
        Command::Grants(g) => crate::grants::run(&context(cli)?, g),
        Command::Secrets(s) => crate::secrets::run(&context(cli)?, s),
        Command::Sextant(c) => crate::sextant::run(&context(cli)?, c),
        Command::Owner(o) => {
            crate::owner::run(&context_with_home(cli, crate::owner::sudo_home())?, o)
        }
    }
}

/// The service lives long: give freed memory back now and then (FT-1913).
/// The first trim is a minute away, so `run` has set up the log by then.
fn trim_memory(memory: &config::Memory) {
    if !memory.trim {
        return;
    }
    let every = Duration::from_secs(u64::from(memory.trim_every_s));
    if let Err(e) = recognizer::alloc::trim_periodically(every, log_trim) {
        logging::error(
            "no memory trim thread, freed memory stays resident",
            &[("reason", &e.to_string())],
        );
    }
}

fn log_trim(t: &recognizer::alloc::Trim) {
    let mib = |b: Option<u64>| b.map_or("unknown".to_string(), |b| (b >> 20).to_string());
    logging::info(
        "memory trimmed",
        &[
            ("resident_before_mib", &mib(t.before.map(|r| r.total))),
            ("resident_after_mib", &mib(t.after.map(|r| r.total))),
            ("anon_before_mib", &mib(t.before.and_then(|r| r.anon))),
            ("anon_after_mib", &mib(t.after.and_then(|r| r.anon))),
            ("ms", &t.ms.to_string()),
        ],
    );
}

fn install(ctx: &Ctx, user: Option<&str>, start: bool) -> Result<u8, String> {
    logging::init(
        logging::Level::Info,
        logging::Format::Text,
        ctx.config.time_zone.clone(),
    );
    // Check the config now, so a typo fails here and not at every restart.
    Config::load(&ctx.config_file).map_err(|e| e.to_string())?;
    if !ctx.config_file.exists() {
        if let Some(dir) = ctx.config_file.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::write(&ctx.config_file, config::TEMPLATE)
            .map_err(|e| format!("{}: {e}", ctx.config_file.display()))?;
        println!("wrote a default config to {}", ctx.config_file.display());
    }
    let empty = fs::read_dir(&ctx.dirs.data)
        .map(|rd| {
            rd.flatten()
                .all(|e| e.file_name() == LOCK_FILE || e.file_name() == crate::store::MCP_RUN_DIR)
        })
        .unwrap_or(true);
    if empty {
        eprintln!(
            "WARNING: the data dir {} is empty. If you are moving from another machine, do not start the service yet:\n  run `flynnosd install --no-start`, then `flynnosd import <file>` (import needs an empty dir), then start the service.\n  Starting it now creates a new empty history there.",
            ctx.dirs.data.display()
        );
    }
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| format!("cannot find this binary: {e}"))?;
    let spec = ServiceSpec {
        exe,
        config_file: ctx.config_file.clone(),
        data_dir: ctx.dirs.data.clone(),
        log_dir: ctx.dirs.log.clone(),
        user: user.unwrap_or(DEFAULT_SERVICE_USER).to_string(),
        allow_addresses: crate::devices::allowed_addresses(&ctx.config),
    };
    let msg = service::install(&spec, start).map_err(|e| e.to_string())?;
    println!("{msg}");
    println!("data dir: {}", ctx.dirs.data.display());
    println!("check it with: flynnosd status");
    Ok(0)
}

fn status(ctx: &Ctx) -> Result<u8, String> {
    println!("data dir: {}", ctx.dirs.data.display());
    println!("config:   {}", ctx.config_file.display());
    println!(
        "time zone: {} (now {})",
        ctx.config.time_zone,
        ctx.config.time_zone.format(logging::now_ms())
    );
    match service::status() {
        Ok(s) => println!(
            "service:  {} ({}, {}{})",
            s.manager,
            if s.installed {
                "installed"
            } else {
                "not installed"
            },
            if s.running { "running" } else { "not running" },
            s.pid.map(|p| format!(", pid {p}")).unwrap_or_default()
        ),
        Err(e) => println!("service:  unavailable ({e})"),
    }
    if !ctx.config.health_enabled {
        // Only reads the lock file; taking the lock could make a starting daemon fail.
        let pid = DataLock::recorded_pid(&ctx.dirs.data).filter(|p| process_exists(*p));
        match pid {
            Some(p) => println!(
                "health:   disabled in the config; pid {p} is recorded in the data dir lock and exists"
            ),
            None => println!(
                "health:   disabled in the config; no running process recorded in the data dir lock"
            ),
        }
        return Ok(if pid.is_some() { 0 } else { 3 });
    }
    match health::query(ctx.config.health_listen) {
        Ok(body) => {
            println!("health:   {body}");
            if let Some(w) = cert_warning(&body) {
                println!("warning:  {w}");
            }
            let code = health_exit(&body);
            if code == EXIT_READ_ONLY {
                println!("warning:  the store is read-only: nothing can be saved");
            }
            Ok(code)
        }
        Err(e) => {
            println!(
                "health:   not responding at {} ({e})",
                ctx.config.health_listen
            );
            Ok(3)
        }
    }
}

/// `status` exit code when the service answers but takes no writes.
const EXIT_READ_ONLY: u8 = 4;

/// The `status` exit code for a `/health` answer: read-only is not healthy
/// (FT-1779); `ok` and `starting` are 0.
fn health_exit(body: &str) -> u8 {
    let v = serde_json::from_str::<serde_json::Value>(body).ok();
    match v.as_ref().and_then(|v| v.get("status")?.as_str()) {
        Some("read_only") => EXIT_READ_ONLY,
        _ => 0,
    }
}

/// A plain line when `/health` says the Portal certificate needs attention.
fn cert_warning(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let c = v.get("portal_cert")?;
    let state = c.get("state")?.as_str()?;
    if state == "ok" {
        return None;
    }
    let days = c.get("days_left").and_then(|d| d.as_i64());
    Some(match (state, days) {
        ("warn", Some(d)) => {
            format!("the Portal certificate has {d} days left; renewal may be failing")
        }
        ("expired", _) => "the Portal certificate has expired".to_string(),
        ("missing", _) => "no Portal certificate found in the certificate folder".to_string(),
        _ => "the Portal certificate could not be read".to_string(),
    })
}

fn process_exists(pid: u32) -> bool {
    // `kill -0` succeeds for a process we may signal. Permission denied still
    // means the process exists (it belongs to another user, e.g. the service account).
    match std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
    {
        Ok(o) if o.status.success() => true,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
            err.contains("not permitted") || err.contains("permission denied")
        }
        Err(_) => false,
    }
}

fn lock_for_copy(data: &Path, what: &str) -> Result<DataLock, String> {
    DataLock::acquire(data).map_err(|e| match e {
        LockError::Held { .. } => format!(
            "{e}; stop the service before {what} (macOS: `launchctl bootout gui/$(id -u)/{}`, Linux: `sudo systemctl stop flynnosd`)",
            service::LAUNCHD_LABEL
        ),
        e => e.to_string(),
    })
}

fn abs_parent_dir(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("/"))
}

/// What to do when `export` refuses over the checkpoints.
const CHECKPOINT_REMEDIES: &str = "\
what to do:
  - history or checkpoints damaged or deleted: restore the newest good backup
  - new or just imported box: run `flynnosd sextant keygen` if it has no card key, move the
    `checkpoints` folder out of the data dir (keep it), then restart the service: it signs a
    new checkpoint within seconds
  - to save what is here first: run export again with --despite-checkpoint-failure; that
    archive is not vouched for, so keep it apart from the good ones";

fn export(ctx: &Ctx, file: &Path, despite_checkpoints: bool) -> Result<u8, String> {
    logging::init(
        logging::Level::Info,
        logging::Format::Text,
        ctx.config.time_zone.clone(),
    );
    let data = &ctx.dirs.data;
    if !data.is_dir() {
        return Err(format!("no data dir at {}", data.display()));
    }
    if file.exists() {
        return Err(format!(
            "{} already exists; not overwriting",
            file.display()
        ));
    }
    let abs_file = std::path::absolute(file).map_err(|e| e.to_string())?;
    let abs_data = fs::canonicalize(data).map_err(|e| e.to_string())?;
    let parent = abs_file.parent().ok_or("bad output path")?;
    let abs_parent = fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    if abs_parent.starts_with(&abs_data) {
        return Err("the archive must be written outside the data dir".into());
    }
    let _lock = lock_for_copy(data, "exporting")?;
    if archive::import_unfinished(data) {
        return Err(format!(
            "{} holds an unfinished import; it is not a complete data dir",
            data.display()
        ));
    }
    let checked = store::check(data).map_err(|e| e.to_string())?;
    // A history cut short replays cleanly: only its checkpoints show it. With
    // checkpoints but no store file at all, the whole history is gone.
    if checked.is_some() || crate::custody::dir(data).exists() {
        let ws = crate::verify::witnesses(data, &ctx.config.sextant.card_key);
        let report = crate::verify::verify_history(data, &ws);
        let problems = report.problems.join("\n  ");
        // No flag gets past a history that is missing or does not replay.
        if report.chain.is_none() {
            return Err(format!(
                "the history cannot be read, so nothing was exported:\n  {problems}"
            ));
        }
        if !report.ok() {
            if !despite_checkpoints {
                return Err(format!(
                    "the signed checkpoints do not vouch for this history, so nothing was exported:\n  {problems}\n{CHECKPOINT_REMEDIES}"
                ));
            }
            eprintln!(
                "WARNING: exporting despite checkpoint problems:\n  {problems}\nWARNING: this archive is NOT vouched for. Its history may be cut short or rewritten. Keep it apart from your good backups and do not replace one with it."
            );
        }
    }
    match checked {
        Some(s) => println!("store verified: {} records", s.records),
        None => println!("no DISC store file in the data dir yet"),
    }
    let part = PathBuf::from(format!("{}.part", abs_file.display()));
    // A leftover from an earlier failed export of the same name.
    let _ = fs::remove_file(&part);
    let result = (|| {
        let written = archive::export(data, &part).map_err(|e| e.to_string())?;
        // Read it back: only an archive that verifies counts as exported.
        let back = archive::verify(&part).map_err(|e| e.to_string())?;
        if back != written {
            return Err("read-back does not match what was written".to_string());
        }
        fs::rename(&part, &abs_file).map_err(|e| e.to_string())?;
        fs::File::open(abs_parent_dir(&abs_file))
            .and_then(|d| d.sync_all())
            .map_err(|e| e.to_string())?;
        Ok(back)
    })();
    match result {
        Ok(s) => {
            println!(
                "exported {} files, {} bytes to {}",
                s.files,
                s.bytes,
                abs_file.display()
            );
            println!("sha256 {}", s.digest_hex());
            Ok(0)
        }
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

fn import(ctx: &Ctx, file: &Path, expect: Option<&str>) -> Result<u8, String> {
    logging::init(
        logging::Level::Info,
        logging::Format::Text,
        ctx.config.time_zone.clone(),
    );
    let data = &ctx.dirs.data;
    if cfg!(target_os = "linux") && !paths::running_as_root() && !ctx.data_explicit {
        return Err(format!(
            "refusing to import into the per-user default {} on Linux: the service reads /var/lib/flynnos. Run it with sudo, or say where with --data-dir",
            data.display()
        ));
    }
    // The service must find what we unpack: refuse to fill a different dir than
    // the installed system service reads.
    if let Some(installed) = service::installed_data_dir()
        && installed != *data
    {
        return Err(format!(
            "the installed system service uses the data dir {}, but this import would unpack into {}; run it with sudo, or pass --data-dir {}",
            installed.display(),
            data.display(),
            installed.display()
        ));
    }
    // Verify before touching the destination at all.
    let summary = archive::verify(file).map_err(|e| e.to_string())?;
    if let Some(want) = expect
        && want != summary.digest_hex()
    {
        return Err(format!(
            "archive digest is {}, expected {want}",
            summary.digest_hex()
        ));
    }
    let _lock = lock_for_copy(data, "importing")?;
    if archive::import_unfinished(data) {
        return Err(format!(
            "{} holds an unfinished import (an earlier import was interrupted); empty the directory (keeping nothing in it) and import again",
            data.display()
        ));
    }
    let others: Vec<_> = fs::read_dir(data)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.file_name() != LOCK_FILE && e.file_name() != crate::store::MCP_RUN_DIR)
        .collect();
    if !others.is_empty() {
        return Err(format!(
            "{} is not empty; import only unpacks into an empty data dir",
            data.display()
        ));
    }
    match unpack(file, data) {
        Ok(records) => {
            println!("store verified: {records}");
            println!("imported {} files, {} bytes", summary.files, summary.bytes);
            println!("sha256 {}", summary.digest_hex());
            println!("IMPORTED INTO: {}", data.display());
            println!(
                "next: flynnosd install   (the service must use that data dir), or flynnosd run"
            );
            Ok(0)
        }
        Err(e) => {
            archive::remove_written(data);
            Err(format!("import failed, nothing was kept: {e}"))
        }
    }
}

/// Unpack into a staging dir inside `data`, verify it there, then move it into
/// place. The `IMPORT-INCOMPLETE` marker stays until the very end, so a kill at
/// any point leaves a data dir that `run` refuses to start on, never a
/// silently shortened history.
fn unpack(file: &Path, data: &Path) -> Result<String, String> {
    let e = |x: std::io::Error| x.to_string();
    let marker = data.join(archive::IMPORT_MARKER);
    let m = fs::File::create(&marker).map_err(e)?;
    m.sync_all().map_err(e)?;
    sync_dir(data)?;
    let staging = data.join(archive::IMPORT_STAGING);
    flynnos_platform::lock::create_private_dir(&staging).map_err(e)?;
    archive::extract(file, &staging).map_err(|x| x.to_string())?;
    let found =
        match store::check(&staging).map_err(|x| format!("unpacked data does not verify: {x}"))? {
            Some(s) => format!("{} records", s.records),
            None => "no DISC store file in the archive".to_string(),
        };
    // Keep the data dir's owner (sudo import into a service-owned dir).
    flynnos_platform::paths::match_owner_recursive(data, &staging).map_err(e)?;
    for entry in fs::read_dir(&staging).map_err(e)? {
        let entry = entry.map_err(e)?;
        fs::rename(entry.path(), data.join(entry.file_name())).map_err(e)?;
    }
    fs::remove_dir(&staging).map_err(e)?;
    sync_dir(data)?;
    fs::remove_file(&marker).map_err(e)?;
    sync_dir(data)?;
    Ok(found)
}

fn sync_dir(dir: &Path) -> Result<(), String> {
    fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYS: &str = "/etc/flynnos/flynnosd.toml";

    /// FT-1779: a read-only store is not a healthy `status`.
    #[test]
    fn a_read_only_health_answer_fails_status() {
        let body = r#"{"status":"read_only","reason":"a write failed","version":"1"}"#;
        assert_eq!(health_exit(body), EXIT_READ_ONLY);
        assert_eq!(health_exit(r#"{"status":"ok"}"#), 0);
        assert_eq!(health_exit(r#"{"status":"starting"}"#), 0);
    }

    #[test]
    fn cert_warning_speaks_only_when_something_is_wrong() {
        let j = |c: &str| format!("{{\"status\":\"ok\",\"portal_cert\":{c}}}");
        assert_eq!(cert_warning("{\"status\":\"ok\"}"), None);
        assert_eq!(
            cert_warning(&j("{\"state\":\"ok\",\"days_left\":40}")),
            None
        );
        let w = cert_warning(&j("{\"state\":\"warn\",\"days_left\":9}")).unwrap();
        assert!(w.contains("9 days"), "{w}");
        assert!(
            cert_warning(&j("{\"state\":\"expired\",\"days_left\":-2}"))
                .unwrap()
                .contains("expired")
        );
        assert!(cert_warning(&j("{\"state\":\"missing\",\"days_left\":null}")).is_some());
        assert_eq!(cert_warning("not json"), None);
    }

    fn pick(user: &str, existing: &[&str]) -> (PathBuf, bool) {
        let have: Vec<PathBuf> = existing.iter().map(PathBuf::from).collect();
        pick_config_file(PathBuf::from(user), Path::new(SYS), &|p| {
            have.iter().any(|h| h == p)
        })
    }

    /// Sea FT-220: the service user's empty XDG config must not hide the
    /// system config `install` wrote.
    #[test]
    fn system_config_used_when_user_config_missing() {
        let u = "/var/lib/flynnos/.config/flynnos/flynnosd.toml";
        assert_eq!(pick(u, &[SYS]), (PathBuf::from(SYS), true));
    }

    #[test]
    fn user_config_wins_when_it_exists() {
        let u = "/home/a/.config/flynnos/flynnosd.toml";
        assert_eq!(pick(u, &[u, SYS]), (PathBuf::from(u), false));
    }

    #[test]
    fn user_default_kept_when_no_system_config() {
        let u = "/home/a/.config/flynnos/flynnosd.toml";
        assert_eq!(pick(u, &[]), (PathBuf::from(u), false));
    }

    #[test]
    fn named_config_disables_fallback() {
        assert!(!config_given(false, false, false));
        assert!(config_given(true, false, false));
        assert!(config_given(false, true, false));
        assert!(config_given(false, false, true));
    }

    fn data(explicit: bool, cfg: Option<&str>, sys: bool, inst: Option<&str>) -> PathBuf {
        pick_data_dir(
            PathBuf::from("/home/a/.local/share/flynnos"),
            explicit,
            cfg.map(Path::new),
            sys,
            inst.map(PathBuf::from),
        )
    }

    #[test]
    fn explicit_data_dir_beats_everything() {
        assert_eq!(
            data(true, Some("/c"), true, Some("/i")),
            PathBuf::from("/home/a/.local/share/flynnos")
        );
    }

    #[test]
    fn config_data_dir_beats_installed_and_constant() {
        assert_eq!(
            data(false, Some("/c"), true, Some("/i")),
            PathBuf::from("/c")
        );
    }

    #[test]
    fn installed_data_dir_beats_constant_on_fallback() {
        assert_eq!(data(false, None, true, Some("/i")), PathBuf::from("/i"));
        assert_eq!(
            data(false, None, true, None),
            PathBuf::from(SYSTEM_DATA_DIR)
        );
    }

    #[test]
    fn no_fallback_keeps_os_default() {
        assert_eq!(
            data(false, None, false, Some("/i")),
            PathBuf::from("/home/a/.local/share/flynnos")
        );
    }

    #[test]
    fn root_default_is_not_reported_as_fallback() {
        assert_eq!(pick(SYS, &[SYS]), (PathBuf::from(SYS), false));
    }
}
