//! `flynnos-resolver`: the Portal's offline resolver on ARCADE.
//!
//! ```text
//! flynnos-resolver run --config FILE
//! flynnos-resolver check-config --config FILE
//! ```

use flynnos_resolver::COMMANDS;
use flynnos_resolver::config::Config;
use flynnos_resolver::limit::RateLimiter;
use flynnos_resolver::server::{Shared, serve_tcp, serve_udp};
use std::net::{TcpListener, UdpSocket};
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;

fn usage() -> String {
    let mut s = String::from("usage:\n");
    for (_, synopsis, help) in COMMANDS {
        s.push_str(&format!("  flynnos-resolver {synopsis}\n      {help}\n"));
    }
    s
}

fn config_arg(args: &[String]) -> Result<PathBuf, String> {
    match args {
        [flag, path] if flag == "--config" => Ok(PathBuf::from(path)),
        _ => Err(usage()),
    }
}

fn summary(c: &Config) -> String {
    format!(
        "{} name{} -> {} on {} (udp{}), ttl {}s, {} queries/s per source (burst {})",
        c.zone.len(),
        if c.zone.len() == 1 { "" } else { "s" },
        c.zone.a,
        c.listen,
        if c.tcp { " and tcp" } else { "" },
        c.zone.ttl,
        c.rate_per_s,
        c.burst
    )
}

fn run(c: Config) -> Result<(), String> {
    let udp =
        UdpSocket::bind(c.listen).map_err(|e| format!("cannot bind udp {}: {e}", c.listen))?;
    let tcp = if c.tcp {
        Some(
            TcpListener::bind(c.listen)
                .map_err(|e| format!("cannot bind tcp {}: {e}", c.listen))?,
        )
    } else {
        None
    };
    eprintln!("flynnos-resolver: {}", summary(&c));
    let shared = Shared::new(c.zone.clone(), RateLimiter::new(c.rate_per_s, c.burst));
    let mut threads = Vec::new();
    if let Some(l) = tcp {
        let s = shared.clone();
        threads.push(thread::spawn(move || serve_tcp(l, s)));
    }
    threads.push(thread::spawn(move || serve_udp(udp, shared)));
    for t in threads {
        let _ = t.join();
    }
    Err("a listener stopped".into())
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
            println!("flynnos-resolver {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "check-config" => config_arg(&args[1..])
            .and_then(|p| Config::load(&p))
            .map(|c| println!("ok: {}", summary(&c))),
        "run" => config_arg(&args[1..])
            .and_then(|p| Config::load(&p))
            .and_then(run),
        _ => Err(usage()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("flynnos-resolver: {e}");
            ExitCode::from(1)
        }
    }
}
