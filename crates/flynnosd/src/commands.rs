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

/// Everything resolved from flags, environment and the config file.
pub struct Ctx {
    pub dirs: Dirs,
    pub config_file: PathBuf,
    pub config: Config,
}

/// Flags beat environment beats config file beats the OS default, for the data dir.
pub fn context(cli: &Cli) -> Result<Ctx, String> {
    let mut dirs = paths::current(&cli.overrides).map_err(|e| e.to_string())?;
    let config_file = cli
        .config
        .clone()
        .or_else(|| {
            std::env::var_os("FLYNNOS_CONFIG")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| paths::config_file(&dirs.config));
    let config =
        Config::load(&config_file).map_err(|e| format!("{}: {e}", config_file.display()))?;
    let env_data = std::env::var_os("FLYNNOS_DATA_DIR").is_some_and(|v| !v.is_empty());
    if cli.overrides.data.is_none()
        && !env_data
        && let Some(d) = &config.data_dir
    {
        dirs.data = d.clone();
    }
    Ok(Ctx {
        dirs,
        config_file,
        config,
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
            daemon::run(&ctx)?;
            Ok(0)
        }
        Command::Paths => {
            let ctx = context(cli)?;
            println!("config_file={}", ctx.config_file.display());
            println!("config_dir={}", ctx.dirs.config.display());
            println!("data_dir={}", ctx.dirs.data.display());
            println!("log_dir={}", ctx.dirs.log.display());
            Ok(0)
        }
        Command::Install { user, start } => install(&context(cli)?, user.as_deref(), *start),
        Command::Uninstall => {
            let msg = service::uninstall().map_err(|e| e.to_string())?;
            println!("{msg}");
            Ok(0)
        }
        Command::Status => status(&context(cli)?),
        Command::Export { file } => export(&context(cli)?, file),
        Command::Import { file, sha256 } => import(&context(cli)?, file, sha256.as_deref()),
    }
}

fn install(ctx: &Ctx, user: Option<&str>, start: bool) -> Result<u8, String> {
    logging::init(logging::Level::Info, logging::Format::Text);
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
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| format!("cannot find this binary: {e}"))?;
    let spec = ServiceSpec {
        exe,
        config_file: ctx.config_file.clone(),
        data_dir: ctx.dirs.data.clone(),
        log_dir: ctx.dirs.log.clone(),
        user: user.unwrap_or(DEFAULT_SERVICE_USER).to_string(),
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
        let held = DataLock::is_held(&ctx.dirs.data);
        println!(
            "health:   disabled in the config; data dir lock is {}",
            if held { "held" } else { "free" }
        );
        return Ok(if held { 0 } else { 3 });
    }
    match health::query(ctx.config.health_listen) {
        Ok(body) => {
            println!("health:   {body}");
            Ok(0)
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

fn lock_for_copy(data: &Path, what: &str) -> Result<DataLock, String> {
    DataLock::acquire(data).map_err(|e| match e {
        LockError::Held { .. } => format!(
            "{e}; stop the service before {what} (macOS: `launchctl bootout gui/$(id -u)/{}`, Linux: `sudo systemctl stop flynnosd`)",
            service::LAUNCHD_LABEL
        ),
        e => e.to_string(),
    })
}

fn export(ctx: &Ctx, file: &Path) -> Result<u8, String> {
    logging::init(logging::Level::Info, logging::Format::Text);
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
    match store::check(data).map_err(|e| e.to_string())? {
        Some(s) => println!("store verified: {} records", s.records),
        None => println!("no DISC store file in the data dir yet"),
    }
    let part = PathBuf::from(format!("{}.part", abs_file.display()));
    let result = (|| {
        let written = archive::export(data, &part).map_err(|e| e.to_string())?;
        // Read it back: only an archive that verifies counts as exported.
        let back = archive::verify(&part).map_err(|e| e.to_string())?;
        if back != written {
            return Err("read-back does not match what was written".to_string());
        }
        fs::rename(&part, &abs_file).map_err(|e| e.to_string())?;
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
    logging::init(logging::Level::Info, logging::Format::Text);
    let data = &ctx.dirs.data;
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
    let others: Vec<_> = fs::read_dir(data)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.file_name() != LOCK_FILE)
        .collect();
    if !others.is_empty() {
        return Err(format!(
            "{} is not empty; import only unpacks into an empty data dir",
            data.display()
        ));
    }
    archive::extract(file, data).map_err(|e| e.to_string())?;
    match store::check(data) {
        Ok(Some(s)) => println!("store verified: {} records", s.records),
        Ok(None) => println!("no DISC store file in the archive"),
        Err(e) => {
            archive::remove_written(data);
            return Err(format!(
                "unpacked data does not verify, removed it again: {e}"
            ));
        }
    }
    println!(
        "imported {} files, {} bytes into {}",
        summary.files,
        summary.bytes,
        data.display()
    );
    println!("sha256 {}", summary.digest_hex());
    println!("next: flynnosd install   (or flynnosd run)");
    Ok(0)
}
