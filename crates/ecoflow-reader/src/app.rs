//! The program: service mode, bench read (`--once`, `--dump`) and `--write`.

use crate::bench;
use crate::cli::{self, Args};
use crate::config::Config;
use crate::controls::{CONTROLS, Kind};
use crate::device::{self, Engine};
use crate::log;
use crate::mqtt::{self, MqttSink};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Instant;

const DEFAULT_OPTIONS: &str = "/data/options.json";

pub fn main() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match cli::parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ecoflow-reader: {e}\n\n{}", cli::USAGE);
            return 2;
        }
    };
    if args.help {
        print!("{}", cli::USAGE);
        return 0;
    }
    if args.version {
        println!("ecoflow-reader {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    if args.list_controls {
        print_controls();
        return 0;
    }
    match run(&args) {
        Ok(()) => 0,
        Err(e) => {
            log::error(&e);
            1
        }
    }
}

pub fn print_controls() {
    for c in CONTROLS {
        let how = match c.kind {
            Kind::Switch => "ON or OFF".to_string(),
            Kind::Number {
                min,
                max,
                step,
                unit,
            } => format!("{min} to {max}{unit}, step {step}"),
            Kind::Select(o) => o.iter().map(|(l, _)| *l).collect::<Vec<_>>().join(" | "),
        };
        println!("{:<20} {:<32} {how}", c.key, c.name);
    }
    println!(
        "{:<20} {:<32} {} (button; cuts all power, confirmed when the unit goes quiet)",
        crate::controls::POWER_OFF,
        "Power off",
        crate::controls::POWER_OFF_PRESS
    );
}

fn load(args: &Args) -> Result<Config, String> {
    let path = args.config.clone().or_else(|| {
        (args.host.is_none() && std::path::Path::new(DEFAULT_OPTIONS).exists())
            .then(|| DEFAULT_OPTIONS.to_string())
    });
    let mut cfg = match (&path, &args.host) {
        (Some(p), _) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| format!("cannot read options: {}", e.kind()))?;
            Config::parse(&text)?
        }
        (None, Some(h)) => Config::from_value(&json!({"host": h, "port": args.port}))?,
        (None, None) => {
            return Err("no options: give --config FILE or --host ADDRESS".into());
        }
    };
    if let (Some(_), Some(h)) = (&path, &args.host) {
        cfg.host = h.clone();
    }
    log::set_level(&cfg.log_level);
    if args.allow_writes {
        cfg.allow_writes = true;
    }
    cfg.apply_env(|k| std::env::var(k).ok())?;
    Ok(cfg)
}

fn run(args: &Args) -> Result<(), String> {
    let cfg = load(args)?;
    if let Some(w) = &args.write {
        return write_once(args, &cfg, w);
    }
    if args.once || args.dump {
        let mut s = device::open(&cfg.host, cfg.port)?;
        let cap = bench::listen(&mut s, 15)?;
        bench::print_state(&cap, args.dump);
        return Ok(());
    }
    serve(cfg)
}

fn write_once(args: &Args, cfg: &Config, assign: &str) -> Result<(), String> {
    let (key, text) = cli::parse_assignment(assign)?;
    if args.yes && !cfg.allow_writes {
        return Err("refused: writes are off. Add --allow-writes (or set allow_writes).".into());
    }
    let mut s = device::open(&cfg.host, cfg.port)?;
    let out = bench::write_once(&mut s, &key, &text, args.yes, cfg.write_timeout)?;
    print!("{out}");
    Ok(())
}

fn serve(cfg: Config) -> Result<(), String> {
    let mq = cfg
        .mqtt
        .clone()
        .ok_or("no MQTT broker: the add-on passes it in; for a manual run set ECOFLOW_MQTT_HOST")?;
    let topics = crate::discovery::Topics::new(&cfg.slug);
    let (tx, rx) = mpsc::channel();
    let (client, generation) = mqtt::connect(&mq, vec![(topics, tx)], cfg.allow_writes);
    let stop = AtomicBool::new(false);
    log::info(&format!(
        "starting: writes {}, publishing every {} s",
        if cfg.allow_writes { "ON" } else { "off" },
        cfg.poll_interval.as_secs()
    ));
    let engine = Engine::new(
        cfg.clone(),
        MqttSink(client),
        &mq.discovery_prefix,
        Instant::now(),
    );
    device::serve(engine, &cfg, &rx, &generation, &stop);
    Ok(())
}
