//! `flynnos-periscope`: the PERISCOPE service on ARCADE.
//!
//! ```text
//! flynnos-periscope run --config FILE
//! flynnos-periscope check-config --config FILE
//! ```

use flynnos_periscope::COMMANDS;
use flynnos_periscope::config::{Config, TokenId, read_tokens, read_webhook_secret};
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> String {
    let mut s = String::from("usage:\n");
    for (_, synopsis, help) in COMMANDS {
        s.push_str(&format!("  flynnos-periscope {synopsis}\n      {help}\n"));
    }
    s
}

fn config_arg(args: &[String]) -> Result<PathBuf, String> {
    match args {
        [flag, path] if flag == "--config" => Ok(PathBuf::from(path)),
        _ => Err(usage()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        eprint!("{}", usage());
        return ExitCode::from(2);
    };
    let result = match cmd.as_str() {
        "--help" | "-h" | "help" => {
            print!("{}", usage());
            return ExitCode::SUCCESS;
        }
        "--version" | "-V" => {
            println!("flynnos-periscope {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "check-config" => config_arg(&args[1..])
            .and_then(|p| Config::load(&p))
            .and_then(|c| {
                let tokens = read_tokens(&c)?;
                let names: Vec<String> = tokens
                    .ids()
                    .map(|id| match id {
                        TokenId::Owner(o) => o.clone(),
                        TokenId::Default => "default".into(),
                    })
                    .collect();
                let hook = match &c.webhook {
                    Some(w) => {
                        read_webhook_secret(&w.secret_file)?;
                        format!(
                            "; webhook on {} (min_gap_s {}), its secret file private",
                            w.listen, w.min_gap_s
                        )
                    }
                    None => String::new(),
                };
                println!(
                    "ok: {} repositories, every {}s, state in {}; {} token files ({}), each private{hook}",
                    c.repos.len(),
                    c.interval_s,
                    c.state_dir.display(),
                    names.len(),
                    names.join(", ")
                );
                Ok(())
            }),
        "run" => config_arg(&args[1..])
            .and_then(|p| Config::load(&p))
            .and_then(|c| flynnos_periscope::service::run(&c)),
        _ => Err(usage()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("flynnos-periscope: {}", e.trim_end());
            ExitCode::from(1)
        }
    }
}
