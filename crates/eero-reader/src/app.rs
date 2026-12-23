//! `main`: wires the command line to login, once and the service.

use crate::api::{Eero, Session};
use crate::cli::{self, Command};
use crate::config::Config;
use crate::http::Https;
use crate::log;
use crate::login;
use crate::model::Network;
use crate::publish::iso_utc;
use crate::service::{self, Poller};
use crate::session::FileStore;
use crate::topology;
use std::io::{self, Write};

fn load_config(path: Option<&str>) -> Result<Config, String> {
    match path {
        None => Ok(Config::default()),
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| format!("cannot read config {p}: {:?}", e.kind()))?;
            let mut c = Config::parse(&text)?;
            c.apply_env(|k| std::env::var(k).ok())?;
            Ok(c)
        }
    }
}

/// Counts that show which uncertain fields eero really sends. No MACs, names or IPs.
pub fn summary(net: &Network) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let connected: Vec<_> = net
        .clients
        .iter()
        .filter(|c| c.connected == Some(true))
        .collect();
    let matched = connected
        .iter()
        .filter(|c| topology::client_node(c, &net.nodes).is_some())
        .count();
    let _ = writeln!(
        s,
        "network: {} (status {}, internet {}, mesh {})",
        net.name,
        net.status.as_deref().unwrap_or("?"),
        net.internet_status.as_deref().unwrap_or("?"),
        net.mesh_status.as_deref().unwrap_or("?")
    );
    let _ = writeln!(s, "premium: {}", net.premium.as_deref().unwrap_or("?"));
    match &net.speed {
        Some(sp) => {
            let _ = writeln!(
                s,
                "speed test: down {:?} Mbit/s, up {:?} Mbit/s, latency {:?} ms, at {}",
                sp.down_mbps,
                sp.up_mbps,
                sp.latency_ms,
                sp.date.as_deref().unwrap_or("?")
            );
        }
        None => {
            let _ = writeln!(s, "speed test: none");
        }
    }
    let _ = writeln!(s, "nodes: {}", net.nodes.len());
    for n in &net.nodes {
        let _ = writeln!(
            s,
            "  - {} ({}): status {}, {}{}, mesh bars {:?}, firmware {}, clients {:?}, upstream given {}",
            n.location,
            n.model,
            n.status,
            if n.gateway { "gateway, " } else { "" },
            n.backhaul,
            n.mesh_bars,
            n.firmware.as_deref().unwrap_or("?"),
            n.clients,
            n.upstream_link.is_some()
        );
    }
    let wifi: Vec<_> = connected
        .iter()
        .filter(|c| c.connection != "wired")
        .collect();
    let _ = writeln!(
        s,
        "clients: {} known, {} connected ({} wireless, {} wired)",
        net.clients.len(),
        connected.len(),
        wifi.len(),
        connected.len() - wifi.len()
    );
    let _ = writeln!(
        s,
        "  on a known node (source matched): {matched}/{}",
        connected.len()
    );
    let _ = writeln!(
        s,
        "  wireless with signal dBm: {}/{}",
        wifi.iter().filter(|c| c.signal_dbm.is_some()).count(),
        wifi.len()
    );
    let _ = writeln!(
        s,
        "  wireless with band: {}/{}",
        wifi.iter().filter(|c| c.band.is_some()).count(),
        wifi.len()
    );
    let _ = writeln!(
        s,
        "  with live usage: {}/{}",
        connected
            .iter()
            .filter(|c| c.usage_down_mbps.is_some() || c.usage_up_mbps.is_some())
            .count(),
        connected.len()
    );
    let _ = writeln!(
        s,
        "  with manufacturer: {}/{}",
        connected.iter().filter(|c| c.maker.is_some()).count(),
        connected.len()
    );
    s
}

pub fn main() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match cli::parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("eero-reader: {e}\n\n{}", cli::USAGE);
            return 2;
        }
    };
    match run(args) {
        Ok(()) => 0,
        Err(e) => {
            log::error(&e);
            1
        }
    }
}

fn run(args: cli::Args) -> Result<(), String> {
    match args.command {
        Command::Help => {
            print!("{}", cli::USAGE);
            Ok(())
        }
        Command::Version => {
            println!("eero-reader {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Login => {
            let cfg = load_config(args.config.as_deref())?;
            let path = args
                .session_file
                .map_or(cfg.session_file.clone(), Into::into);
            let api = Eero::new(Https::new(&cfg.api_base, 25)?);
            let store = FileStore::new(&path);
            let stdin = io::stdin();
            let mut err = io::stderr();
            login::run(
                &api,
                &store,
                &path.display().to_string(),
                &mut stdin.lock(),
                &mut err,
            )
        }
        Command::LoginStep => {
            let path = args.config.ok_or("login-step needs --config FILE")?;
            let cfg = load_config(Some(&path))?;
            let options: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read {path}: {:?}", e.kind()))?,
            )
            .map_err(|_| "login-step needs the add-on's options.json".to_string())?;
            let api = Eero::new(Https::new(&cfg.api_base, 25)?);
            let session = FileStore::new(&cfg.session_file);
            let mut pending_path = cfg.session_file.clone().into_os_string();
            pending_path.push(".pending");
            let pending = FileStore::new(pending_path);
            let step =
                crate::addon::login_step(&options, &api, &session, &pending, &mut |m| log::info(m));
            println!("{}", step.word());
            Ok(())
        }
        Command::Once => {
            let cfg = load_config(args.config.as_deref())?;
            let store = FileStore::new(
                args.session_file
                    .map_or(cfg.session_file.clone(), Into::into),
            );
            let session = Session::open(Eero::new(Https::new(&cfg.api_base, 25)?), store)?;
            let net = Poller::new(session, cfg.network.clone())
                .poll()
                .map_err(|e| e.to_string())?;
            print!("{}", summary(&net));
            if args.topology {
                let t = topology::build(&net, &iso_utc(service::now_epoch()));
                println!("{}", topology::fit(t, cfg.topology_max_bytes).0);
            }
            let _ = io::stdout().flush();
            Ok(())
        }
        Command::Run => {
            let path = args.config.ok_or("run needs --config FILE")?;
            let cfg = load_config(Some(&path))?;
            service::run(&cfg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::fixtures::sample;

    #[test]
    fn summary_has_counts_and_no_identifiers() {
        let s = summary(&sample());
        assert!(s.contains("nodes: 3"));
        assert!(s.contains("on a known node (source matched): 3/4"));
        assert!(s.contains("wireless with signal dBm: 3/3"));
        assert!(s.contains("with live usage: 2/4"));
        for private in [
            "00:00:5e",
            "192.0.2",
            "Test Laptop",
            "Synthetic Co",
            "SYNTH05",
        ] {
            assert!(!s.contains(private), "{private}");
        }
    }
}
