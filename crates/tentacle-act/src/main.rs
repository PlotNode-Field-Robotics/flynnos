//! `tentacle-act [--dry-run]`: read one signed order on stdin, check it,
//! run it, print one JSON result. Exit 0 when every action worked, 1 when
//! one failed, 2 when the order was refused.
//!
//! The config path is fixed (`/etc/tentacle/tentacle.toml`) and there is
//! deliberately no option to change it: the caller must not be able to
//! hand root its own config, key or nonce file. The config, Kora's key and
//! the nonce directory are believed only when root owns them and nobody
//! else can write them.
//!
//! How it is started: `crates/tentacle/dist/tentacle-act.socket` and
//! `tentacle-act@.service` (socket activation, one root process per
//! connection, stdin and stdout on the socket). The Tentacle runs with
//! `NoNewPrivileges`, so it can never use sudo; it only connects to the
//! socket. Both units ship disabled, like `act`.
//!
//! Linux only. On other systems only `--dry-run` works.

use std::io::Read;
use std::path::Path;

use tentacle_act::{ActResult, Ctx, NonceStore, SystemRunner, config, handle};

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn refuse(why: &str, dry_run: bool) -> ! {
    let r = ActResult {
        v: tentacle_act::RESULT_V,
        order: String::new(),
        ok: false,
        refused: Some(why.to_string()),
        dry_run,
        steps: Vec::new(),
    };
    println!("{}", serde_json::to_string(&r).unwrap_or_default());
    std::process::exit(2);
}

fn main() {
    let mut dry_run = false;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--help" | "-h" => {
                println!(
                    "usage: tentacle-act [--dry-run] < order.json\n       tentacle-act --version"
                );
                return;
            }
            "--version" | "-V" => {
                println!("tentacle-act {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => refuse("unknown argument", dry_run),
        }
    }
    if !cfg!(target_os = "linux") && !dry_run {
        refuse("tentacle-act runs actions on Linux only", dry_run);
    }
    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => refuse(&e, dry_run),
    };
    let mut input = Vec::new();
    if std::io::stdin()
        .take(tentacle_act::MAX_INPUT as u64 + 1)
        .read_to_end(&mut input)
        .is_err()
    {
        refuse("cannot read stdin", dry_run);
    }
    let mut nonces = if dry_run {
        NonceStore::in_memory()
    } else {
        // The directory must be root's alone before the lock and store
        // inside it are trusted. Opening takes the lock, which is held
        // until this process exits, across the claim and every action.
        let dir = cfg
            .nonce_file
            .parent()
            .unwrap_or(Path::new(config::NONCE_DIR));
        if let Err(e) = tentacle_act::secure::check_dir(dir, 0, None) {
            refuse(&format!("nonce directory: {e}"), dry_run);
        }
        match NonceStore::open(cfg.nonce_file.clone()) {
            Ok(n) => n,
            Err(e) => refuse(&e, dry_run),
        }
    };
    let mut runner = SystemRunner;
    let result = handle(
        &input,
        Ctx {
            config: &cfg,
            now_ms: now_ms(),
            nonces: &mut nonces,
            runner: &mut runner,
            dry_run,
        },
    );
    println!("{}", serde_json::to_string(&result).unwrap_or_default());
    std::process::exit(result.exit_code());
}
