//! `flynnos-pin pin DIR [--name NAME]... -- <door command...>` and
//! `flynnos-pin pin-verify DIR`: the workers' pinned procedures (FT-174,
//! [`flynnos_pin::pin`]).
//!
//! `flynnos-pin plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]...
//! [--timeout-s N] -- <door command...>`: the confirmed procedures as a Claude Code
//! plugin folder (FT-173, [`flynnos_pin::plugin`]). Render only: the push to the
//! private repo waits on FT-215.
//!
//! Exit codes: 0 done, 1 refused, 2 usage or a config that does not parse.

use flynnos_door::LineRpc;
use flynnos_pin::config;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

fn usage() -> ExitCode {
    eprintln!(
        "usage: flynnos-pin pin|pin-verify|plugin-render ...\n\
         usage: flynnos-pin plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]... [--timeout-s N] -- <door command...>\n\
         usage: flynnos-pin pin DIR [--name NAME]... [--timeout-s N] -- <door command...>\n\
         usage: flynnos-pin pin-verify DIR [--expect NAME=DIGEST]... [--timeout-s N] [-- <door command...>]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("pin") => pin_main(&args),
        Some("pin-verify") => pin_verify_main(&args),
        Some("plugin-render") => plugin_render_main(&args),
        _ => usage(),
    }
}

/// `pin DIR [--name N]... [--timeout-s N] -- <door...>`: the workers'
/// pinned procedures (FT-174). Prints `{"pinned":[{name,version,digest}]}`;
/// exit 0 done, 1 refused (nothing written), 2 usage.
fn pin_main(args: &[String]) -> ExitCode {
    let (mut dir, mut names, mut timeout, mut door) = (None, Vec::new(), 120u64, Vec::new());
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" if i + 1 < args.len() => {
                names.push(args[i + 1].clone());
                i += 1;
            }
            "--timeout-s" if i + 1 < args.len() => match args[i + 1].parse() {
                Ok(n) => {
                    timeout = n;
                    i += 1;
                }
                Err(_) => return usage(),
            },
            "--" => {
                door = args[i + 1..].to_vec();
                break;
            }
            a if dir.is_none() && !a.starts_with('-') => dir = Some(PathBuf::from(a)),
            _ => return usage(),
        }
        i += 1;
    }
    let (Some(dir), false) = (dir, door.is_empty()) else {
        return usage();
    };
    let mut rpc = match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("flynnos-pin pin: the door does not open: {e}");
            return ExitCode::from(1);
        }
    };
    let pins = match flynnos_pin::pin::fetch(&mut rpc, &names) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("flynnos-pin pin: refused, nothing written: {e}");
            return ExitCode::from(1);
        }
    };
    let now = format!("{}", now_secs());
    if let Err(e) = flynnos_pin::pin::write(&dir, &pins, &now, names.is_empty()) {
        eprintln!("flynnos-pin pin: {e}");
        return ExitCode::from(1);
    }
    if let Err(errs) = flynnos_pin::pin::verify(&dir, None, Some(&mut rpc)) {
        for e in errs {
            eprintln!("flynnos-pin pin: written but does not verify: {e}");
        }
        return ExitCode::from(1);
    }
    let list: Vec<serde_json::Value> = pins
        .iter()
        .map(|(p, _)| serde_json::json!({"name": p.name, "version": p.version, "digest": p.digest}))
        .collect();
    println!("{}", serde_json::json!({"pinned": list}));
    ExitCode::SUCCESS
}

/// `plugin-render --out DIR [--config FILE] [--machine NAME] [--name N]...
/// [--timeout-s N] -- <door...>`: render the confirmed desk procedures as a
/// Claude Code plugin folder. The connector URL is `[plugin] plugin_connector_url`
/// from the config file. Prints `{"rendered":[...],"skipped":[...],"tree_digest":..}`;
/// exit 0 done, 1 refused (nothing new is written), 2 usage.
fn plugin_render_main(args: &[String]) -> ExitCode {
    let (mut out, mut config, mut machine) = (None, None, None);
    let (mut names, mut timeout, mut door) = (Vec::new(), 120u64, Vec::new());
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "--config" | "--machine" | "--name" if i + 1 < args.len() => {
                let v = args[i + 1].clone();
                match args[i].as_str() {
                    "--out" => out = Some(PathBuf::from(v)),
                    "--config" => config = Some(PathBuf::from(v)),
                    "--machine" => machine = Some(v),
                    _ => names.push(v),
                }
                i += 1;
            }
            "--timeout-s" if i + 1 < args.len() => match args[i + 1].parse() {
                Ok(n) => {
                    timeout = n;
                    i += 1;
                }
                Err(_) => return usage(),
            },
            "--" => {
                door = args[i + 1..].to_vec();
                break;
            }
            _ => return usage(),
        }
        i += 1;
    }
    let (Some(out), Some(config), false) = (out, config, door.is_empty()) else {
        return usage();
    };
    let url = match std::fs::read_to_string(&config)
        .map_err(|_| "cannot read the config file".to_string())
        .and_then(|t| config::from_flynnos_toml(&t, machine.as_deref()))
    {
        Ok(u) => u,
        Err(e) => {
            eprintln!("flynnos-pin plugin-render: {e}");
            return ExitCode::from(2);
        }
    };
    let mut rpc = match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("flynnos-pin plugin-render: the door does not open: {e}");
            return ExitCode::from(1);
        }
    };
    let got = match flynnos_pin::plugin::fetch(&mut rpc, &names) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("flynnos-pin plugin-render: refused, nothing written: {e}");
            return ExitCode::from(1);
        }
    };
    let tree = match flynnos_pin::plugin::render(&got.procs, &url) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("flynnos-pin plugin-render: refused, nothing written: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = flynnos_pin::plugin::write(&out, &tree) {
        eprintln!("flynnos-pin plugin-render: {e}");
        return ExitCode::from(1);
    }
    let rendered: Vec<serde_json::Value> = got
        .procs
        .iter()
        .map(|(p, _)| serde_json::json!({"name": p.name, "version": p.version, "digest": p.digest}))
        .collect();
    let skipped: Vec<serde_json::Value> = got
        .skipped
        .iter()
        .map(|(n, why)| serde_json::json!({"name": n, "reason": why}))
        .collect();
    println!(
        "{}",
        serde_json::json!({"rendered": rendered, "skipped": skipped,
            "tree_digest": tree.digest, "version": tree.version})
    );
    ExitCode::SUCCESS
}

/// `pin-verify DIR [--expect NAME=DIGEST]... [--timeout-s N] [-- <door...>]`:
/// exit 0 when the pinned copy is whole and matches what is expected
/// (`--expect`, else `FLYNNOS_PIN_EXPECT`) and/or what the server confirmed
/// (the door); 1 with every problem on stderr; 2 usage.
fn pin_verify_main(args: &[String]) -> ExitCode {
    let (mut dir, mut expect, mut timeout, mut door) = (None, Vec::new(), 120u64, Vec::new());
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--expect" if i + 1 < args.len() => {
                expect.push(args[i + 1].clone());
                i += 1;
            }
            "--timeout-s" if i + 1 < args.len() => match args[i + 1].parse() {
                Ok(n) => {
                    timeout = n;
                    i += 1;
                }
                Err(_) => return usage(),
            },
            "--" => {
                door = args[i + 1..].to_vec();
                break;
            }
            a if dir.is_none() && !a.starts_with('-') => dir = Some(PathBuf::from(a)),
            _ => return usage(),
        }
        i += 1;
    }
    let Some(dir) = dir else {
        return usage();
    };
    if expect.is_empty()
        && let Ok(e) = std::env::var(flynnos_pin::pin::EXPECT_ENV)
    {
        expect.push(e);
    }
    let expect = if expect.is_empty() {
        None
    } else {
        match flynnos_pin::pin::parse_expect(&expect) {
            Ok(e) => Some(e),
            Err(e) => {
                eprintln!("flynnos-pin pin-verify: {e}");
                return ExitCode::from(2);
            }
        }
    };
    let mut rpc = if door.is_empty() {
        None
    } else {
        match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("flynnos-pin pin-verify: the door does not open: {e}");
                return ExitCode::from(1);
            }
        }
    };
    let r = flynnos_pin::pin::verify(
        &dir,
        expect.as_deref(),
        rpc.as_mut().map(|d| d as &mut dyn flynnos_door::Door),
    );
    match r {
        Ok(pins) => {
            let list: Vec<serde_json::Value> = pins
                .iter()
                .map(|p| serde_json::json!({"name": p.name, "version": p.version, "digest": p.digest}))
                .collect();
            println!("{}", serde_json::json!({"verified": list}));
            ExitCode::SUCCESS
        }
        Err(errs) => {
            for e in errs {
                eprintln!("flynnos-pin pin-verify: {e}");
            }
            ExitCode::from(1)
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
