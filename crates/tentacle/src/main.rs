//! `tentacle`: Kora's probe on a Linux device or a Mac.
//!
//! ```text
//! tentacle [--config PATH] [--mode warn|observe] [--out FILE]
//! tentacle pubkey [--config PATH]        print the device public key and its fingerprint (makes it on first use)
//! tentacle check-config [--config PATH]  check the config and exit
//! tentacle keygen --out PATH             write a new device key to PATH (0600, never replaces one)
//! tentacle --version
//! ```
//!
//! `--out FILE` is the Proving Ground hook: events, plans and heartbeats
//! go to FILE as JSON Lines instead of being pushed, state lives in a
//! temporary directory, and SIGTERM ends it cleanly (exit 0). Without a
//! config file it runs on the defaults, with the device id from
//! `$TENTACLE_DEVICE` (or `pg`).
//!
//! `keygen --out PATH` is for a device whose root is read-only (the
//! PiKVM): it runs once at install, and the config's `key_file` names
//! PATH. It needs no config, prints the public key and its fingerprint,
//! and refuses to replace a file that is already there.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use tentacle::config::{Config, DEFAULT_PATH, RunMode};
use tentacle::keys::DeviceKey;

const USAGE: &str = "usage: tentacle [--config PATH] [--mode warn|observe] [--out FILE]
       tentacle pubkey [--config PATH]
       tentacle check-config [--config PATH]
       tentacle keygen --out PATH
       tentacle --version";

fn fail(msg: &str, code: i32) -> ! {
    eprintln!("tentacle: {msg}");
    std::process::exit(code);
}

fn main() {
    let mut cmd = "run";
    let mut config_path: Option<PathBuf> = None;
    let mut mode: Option<RunMode> = None;
    let mut out: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1).peekable();
    if let Some(first) = args.peek()
        && (first == "pubkey" || first == "check-config" || first == "keygen" || first == "run")
    {
        cmd = match first.as_str() {
            "pubkey" => "pubkey",
            "check-config" => "check-config",
            "keygen" => "keygen",
            _ => "run",
        };
        args.next();
    }
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => {
                config_path = Some(
                    args.next()
                        .map_or_else(|| fail("--config needs a path", 2), PathBuf::from),
                )
            }
            "--mode" => {
                let m = args.next().unwrap_or_default();
                mode = Some(
                    RunMode::parse(&m).unwrap_or_else(|| fail("--mode is warn or observe", 2)),
                );
            }
            "--out" => {
                out = Some(
                    args.next()
                        .map_or_else(|| fail("--out needs a file", 2), PathBuf::from),
                )
            }
            "--version" | "-V" => {
                println!("tentacle {}", tentacle::VERSION);
                return;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return;
            }
            _ => fail(&format!("unknown argument\n{USAGE}"), 2),
        }
    }

    if cmd == "keygen" {
        if config_path.is_some() || mode.is_some() {
            fail(&format!("keygen takes only --out PATH\n{USAGE}"), 2);
        }
        let path = out.unwrap_or_else(|| fail("keygen needs --out PATH", 2));
        // The same rule as the config's key_file: an absolute path only.
        if !path.is_absolute() {
            fail("keygen --out needs an absolute path", 2);
        }
        let k = DeviceKey::create_new(&path).unwrap_or_else(|e| fail(&e, 1));
        println!("{}", k.public_hex());
        println!("fingerprint {}", k.fingerprint());
        return;
    }

    let explicit = config_path.is_some();
    let path = config_path.unwrap_or_else(|| PathBuf::from(DEFAULT_PATH));
    let mut config = if path.exists() || explicit {
        Config::load(&path).unwrap_or_else(|e| fail(&e, 2))
    } else if out.is_some() {
        let device = std::env::var("TENTACLE_DEVICE").unwrap_or_else(|_| "pg".into());
        // No config: the defaults for the system this runs on (on a Mac,
        // the Linux collectors off and the unified log on).
        let c = Config::defaults(&device);
        c.check().unwrap_or_else(|e| fail(&e, 2));
        c
    } else {
        fail(&format!("no config at {}", path.display()), 2)
    };
    if let Some(m) = mode {
        config.mode = m;
    }
    // Before any arm: a config for another system never runs here, not
    // even once (`pubkey` makes a key, `--out` starts the collectors).
    if !tentacle::SUPPORTED_OS {
        fail("the Tentacle runs on Linux and macOS only", 2);
    }
    if !config.platform.runs_on(std::env::consts::OS) {
        fail(
            &format!(
                "platform = \"{}\" does not run on {}",
                config.platform.as_str(),
                std::env::consts::OS
            ),
            2,
        );
    }

    match cmd {
        "check-config" => {
            println!(
                "config ok: device {}, {} mode",
                config.device,
                config.mode.as_str()
            );
        }
        "pubkey" => {
            let (k, _) = DeviceKey::for_config(&config.state_dir, config.key_file.as_deref())
                .unwrap_or_else(|e| fail(&e, 1));
            println!("{}", k.public_hex());
            println!("fingerprint {}", k.fingerprint());
        }
        _ => {
            let stop = Arc::new(AtomicBool::new(false));
            for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
                if signal_hook::flag::register(sig, Arc::clone(&stop)).is_err() {
                    fail("cannot install the signal handler", 1);
                }
            }
            // TEST BUILD (FT-1239): a deliberate broken release for the live
            // test of the fleet updater's rollback. Only the daemon path
            // (no `--out`) is changed. 0.3.24 removes this block.
            if out.is_none() {
                rollback_test_idle(&stop);
            }
            if let Err(e) = tentacle::agent::run(tentacle::agent::Options { config, out, stop }) {
                fail(&e, 1);
            }
        }
    }
}

/// TEST BUILD (FT-1239): never install by hand. Passes the update's early
/// checks (unit active, `--version` right) but sends Kora nothing, so the
/// heartbeat check fails and the updater rolls back. Runs only after every
/// config check, where the agent would start. Tells systemd it is ready and
/// keeps answering its watchdog (else systemd would kill it at 60 s and the
/// test would end in a different failure), then idles until stopped.
fn rollback_test_idle(stop: &AtomicBool) {
    eprintln!(
        "tentacle 0.3.23: rollback test build for FT-1239: sends nothing; the fleet updater should roll this back"
    );
    let notify = tentacle::sdnotify::Notify::from_env();
    notify.ready("rollback test build for FT-1239");
    let every = notify
        .watchdog_every()
        .unwrap_or(std::time::Duration::from_secs(30));
    // No heartbeat and no events: only the systemd watchdog.
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        notify.watchdog();
        std::thread::sleep(every);
    }
    notify.stopping();
    std::process::exit(0);
}
