//! `tentacle-act [--config PATH] [--dry-run]`: read one signed order on
//! stdin, check it, run it, print one JSON result. Exit 0 when every
//! action worked, 1 when one failed, 2 when the order was refused.
//!
//! Linux only. On other systems only `--dry-run` works.

use std::io::Read;
use std::path::PathBuf;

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
    let mut config_path = PathBuf::from(config::DEFAULT_PATH);
    let mut dry_run = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => match args.next() {
                Some(p) => config_path = PathBuf::from(p),
                None => refuse("--config needs a path", dry_run),
            },
            "--dry-run" => dry_run = true,
            "--help" | "-h" => {
                println!("usage: tentacle-act [--config PATH] [--dry-run] < order.json");
                return;
            }
            _ => refuse("unknown argument", dry_run),
        }
    }
    if !cfg!(target_os = "linux") && !dry_run {
        refuse("tentacle-act runs actions on Linux only", dry_run);
    }
    let cfg = match config::load(&config_path) {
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
        match NonceStore::load(cfg.nonce_file.clone()) {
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
