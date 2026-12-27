//! The program: service mode, bench read (`--once`, `--dump`) and `--write`.

use crate::cli::{self, Args};
use crate::config::{Config, DeviceCfg};
use crate::decode::{self, Snapshot};
use crate::device::{Poller, Sink, publish_down, refuse_command};
use crate::discovery::Topics;
use crate::log;
use crate::modbus::{Client, ClientOptions, Error, Transport};
use crate::mqtt::{self, Command};
use crate::registers::{self, Kind, Policy, WriteError, WriteOutcome};
use crate::serial::Serial;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const DEFAULT_OPTIONS: &str = "/data/options.json";

pub fn main() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match cli::parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("eg4-reader: {e}\n\n{}", cli::USAGE);
            return 2;
        }
    };
    if args.help {
        print!("{}", cli::USAGE);
        return 0;
    }
    if args.version {
        println!("eg4-reader {}", env!("CARGO_PKG_VERSION"));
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

/// Raw option flags from the file, which `Config` does not model.
fn flag(v: &serde_json::Value, key: &str) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(false)
}

fn load(args: &Args) -> Result<(Config, Policy), String> {
    let path = args.config.clone().or_else(|| {
        std::path::Path::new(DEFAULT_OPTIONS)
            .exists()
            .then(|| DEFAULT_OPTIONS.to_string())
    });
    let (mut cfg, mut policy) = match &path {
        Some(p) => {
            let text =
                std::fs::read_to_string(p).map_err(|e| format!("cannot read config: {e}"))?;
            let cfg = Config::parse(&text)?;
            let raw: serde_json::Value = if text.trim_start().starts_with('{') {
                serde_json::from_str(&text).map_err(|e| e.to_string())?
            } else {
                toml::from_str(&text).map_err(|e| e.to_string())?
            };
            if let Some(l) = raw.get("log_level").and_then(|x| x.as_str()) {
                log::set_level(l);
            }
            (
                cfg,
                Policy {
                    allow_writes: flag(&raw, "allow_writes"),
                    allow_power_control: flag(&raw, "allow_power_control"),
                },
            )
        }
        None => (Config::parse("{}")?, Policy::default()),
    };
    cfg.apply_env(|k| std::env::var(k).ok())?;
    if args.allow_writes {
        policy.allow_writes = true;
    }
    if args.allow_power_control {
        policy.allow_power_control = true;
    }
    if let Some(port) = &args.port {
        cfg.devices = vec![DeviceCfg {
            name: "bench".into(),
            slug: "bench".into(),
            port: port.clone(),
            slave: args.slave.unwrap_or(1),
        }];
    }
    Ok((cfg, policy))
}

fn client_opts(cfg: &Config, dev: &DeviceCfg, policy: Policy) -> ClientOptions {
    ClientOptions {
        slave: dev.slave,
        timeout: cfg.timeout,
        allow_writes: policy.allow_writes,
        ..ClientOptions::default()
    }
}

fn run(args: &Args) -> Result<(), String> {
    let (cfg, policy) = load(args)?;
    if cfg.devices.is_empty() {
        return Err(
            "no devices configured: add at least one under `devices` (name and port)".into(),
        );
    }
    if let Some(w) = &args.write {
        return write_once(args, &cfg, policy, w);
    }
    if args.once || args.dump {
        let mut failed = 0;
        for dev in &cfg.devices {
            if let Err(e) = bench_read(dev, &cfg, args) {
                eprintln!("{}: {e}", dev.name);
                failed += 1;
            }
        }
        return if failed == 0 {
            Ok(())
        } else {
            Err(format!("{failed} device(s) failed"))
        };
    }
    serve(cfg, policy)
}

fn pick<'a>(cfg: &'a Config, args: &Args) -> Result<&'a DeviceCfg, String> {
    match (&args.device, cfg.devices.len()) {
        (Some(n), _) => cfg
            .devices
            .iter()
            .find(|d| d.name == *n || d.slug == *n)
            .ok_or_else(|| format!("no device named `{n}`")),
        (None, 1) => Ok(&cfg.devices[0]),
        (None, _) => Err("several devices are configured: choose one with --device NAME".into()),
    }
}

fn write_once(args: &Args, cfg: &Config, policy: Policy, assign: &str) -> Result<(), String> {
    let (reg, text) = cli::parse_assignment(assign)?;
    let dev = pick(cfg, args)?;
    // Validate first, with no port open.
    let (r, raw) = registers::check_write(policy, reg, &text).map_err(|e| e.to_string())?;
    println!(
        "{}: {} (register {}) = {} (raw {raw})",
        dev.name, r.name, r.reg, text
    );
    let port = Serial::open(&dev.port).map_err(|e| e.to_string())?;
    let mut client = Client::new(port, client_opts(cfg, dev, policy));
    if !matches!(r.kind, Kind::Action) {
        match client.read_holding(reg, 1) {
            Ok(v) => println!("current value: {}", r.display(v[0])),
            Err(e) => println!("current value: unreadable ({e})"),
        }
    }
    registers::check_links(&mut client, reg, raw).map_err(|e| format!("refused: {e}"))?;
    if !args.yes {
        println!("dry run: nothing was sent. Add --yes to write it.");
        return Ok(());
    }
    let mut out = |l: String| eprintln!("{l}");
    match registers::perform_write(&mut client, policy, &dev.name, reg, &text, "cli", &mut out) {
        Ok(WriteOutcome::Ok { .. }) => {
            println!("written and verified");
            Ok(())
        }
        Ok(WriteOutcome::Mismatch {
            wrote, read_back, ..
        }) => Err(format!(
            "MISMATCH: wrote {wrote}, read back {}",
            read_back.map_or("nothing".to_string(), |v| v.to_string())
        )),
        Err(WriteError::Refused(r)) => Err(format!("refused: {r}")),
        Err(WriteError::Line(m)) => Err(m),
    }
}

fn print_flags(label: &str, word: Option<u32>, table: &[(u32, &'static str)]) {
    match word {
        None => println!("{label}: unreadable"),
        Some(w) => {
            let names = decode::flag_names(w, table);
            println!(
                "{label}: {}",
                if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                }
            );
        }
    }
}

fn dump_regs(title: &str, start: u16, regs: &[u16]) {
    println!("-- {title} --");
    for (i, v) in regs.iter().enumerate() {
        println!(
            "{:>5}  {:>6}  0x{:04x}  {:>6}",
            start + i as u16,
            v,
            v,
            *v as i16
        );
    }
}

fn bench_read(dev: &DeviceCfg, cfg: &Config, args: &Args) -> Result<(), String> {
    let port = Serial::open(&dev.port).map_err(|e| e.to_string())?;
    let mut c = Client::new(port, client_opts(cfg, dev, Policy::default()));
    println!("== {} ==", dev.name);
    bench_print(&mut c, args)
}

pub(crate) fn bench_print<T: Transport>(c: &mut Client<T>, args: &Args) -> Result<(), String> {
    let serial = c.read_holding(decode::SERIAL_START, decode::SERIAL_COUNT);
    let live_regs = c
        .read_holding(decode::LIVE_START, decode::LIVE_COUNT)
        .map_err(|e| format!("live block: {e}"))?;
    let faults = c.read_holding(decode::FAULT_START, 2).ok();
    let warns = c.read_holding(decode::WARNING_START, 2).ok();
    let s1 = c
        .read_holding(decode::SETTINGS_START, decode::SETTINGS_COUNT)
        .ok();
    let s2 = c
        .read_holding(decode::SETTINGS2_START, decode::SETTINGS2_COUNT)
        .ok();

    match serial.as_ref().ok().and_then(|r| decode::decode_serial(r)) {
        Some(s) if args.show_serial => println!("serial: {s}"),
        Some(_) => println!("serial: (read; hidden, use --show-serial)"),
        None => println!("serial: unreadable"),
    }
    let mut snap = Snapshot {
        live: decode::decode_live(&live_regs),
        faults: faults.as_ref().map(|r| decode::flags32(r[0], r[1])),
        warnings: warns.as_ref().map(|r| decode::flags32(r[0], r[1])),
        ..Snapshot::default()
    };
    for (start, regs) in [
        (decode::SETTINGS_START, &s1),
        (decode::SETTINGS2_START, &s2),
    ] {
        if let Some(regs) = regs {
            for (i, v) in regs.iter().enumerate() {
                snap.settings.insert(start + i as u16, *v);
            }
        }
    }
    if let Some(l) = &snap.live {
        println!(
            "working mode: {}",
            decode::working_mode_name(l.working_mode)
        );
    }
    if let serde_json::Value::Object(m) = snap.to_json() {
        for (k, v) in m {
            if k != "working_mode" {
                println!("{k}: {v}");
            }
        }
    }
    print_flags("fault flags", snap.faults, &decode::FAULT_BITS);
    print_flags("warning flags", snap.warnings, &decode::WARNING_BITS);
    if args.dump {
        dump_regs("live 200..234", decode::LIVE_START, &live_regs);
        if let Some(f) = &faults {
            dump_regs("faults 100..101", decode::FAULT_START, f);
        }
        if let Some(w) = &warns {
            dump_regs("warnings 108..109", decode::WARNING_START, w);
        }
        if let Some(s) = &s1 {
            dump_regs("settings 300..337", decode::SETTINGS_START, s);
        }
        if let Some(s) = &s2 {
            dump_regs("settings 406..420", decode::SETTINGS2_START, s);
        }
        // The serial registers are not dumped: they spell the serial number.
    }
    Ok(())
}

/// How long to wait before trying again to open a serial port.
const OPEN_RETRY: Duration = Duration::from_secs(10);
const PORT_CLOSED: &str = "port closed";

/// Refuse everything in the queue: it was sent while the port was not usable.
fn refuse_queued(dev: &DeviceCfg, rx: &Receiver<Command>) {
    while let Ok((key, payload, _)) = rx.try_recv() {
        refuse_command(&dev.name, &key, &payload, PORT_CLOSED);
    }
}

/// Open the serial port, trying until it works. Commands that arrive before it
/// is open are refused, never kept for later.
fn open_port<T>(
    dev: &DeviceCfg,
    rx: &Receiver<Command>,
    retry: Duration,
    mut open: impl FnMut(&str) -> Result<T, Error>,
) -> T {
    loop {
        match open(&dev.port) {
            Ok(p) => {
                refuse_queued(dev, rx);
                return p;
            }
            Err(e) => log::warn(&format!(
                "{}: cannot open the serial port ({e}); retrying",
                dev.name
            )),
        }
        let until = Instant::now() + retry;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((key, payload, _)) => refuse_command(&dev.name, &key, &payload, PORT_CLOSED),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(left);
                    break;
                }
            }
        }
    }
}

/// [`open_port`], saying before every try that the inverter is not being read:
/// a port that never opens must not leave the last run's values shown as live.
fn open_port_offline<T, S: Sink>(
    dev: &DeviceCfg,
    rx: &Receiver<Command>,
    retry: Duration,
    sink: &mut S,
    mut open: impl FnMut(&str) -> Result<T, Error>,
) -> T {
    let topics = Topics::new(&dev.slug);
    open_port(dev, rx, retry, |port| {
        publish_down(sink, &topics);
        open(port)
    })
}

/// A dead cable keeps failing: try a fresh handle every ~6 failed polls.
/// Commands that came in while the old handle was dead do not run on the new one.
fn reopen_if_failing<T: Transport, S: Sink>(
    poller: &mut Poller<T, S>,
    dev: &DeviceCfg,
    rx: &Receiver<Command>,
    open: impl FnOnce(&str) -> Result<T, Error>,
) {
    let n = poller.consecutive_errors();
    if n == 0 || !n.is_multiple_of(6) {
        return;
    }
    // the old handle holds the port's lock, which would refuse the new one
    poller.release_transport();
    if let Ok(p) = open(&dev.port) {
        refuse_queued(dev, rx);
        poller.replace_transport(p);
        log::info(&format!("{}: serial port reopened", dev.name));
    }
}

/// Run commands as they arrive until the next poll is due.
fn run_commands<T: Transport, S: Sink>(
    poller: &mut Poller<T, S>,
    rx: &Receiver<Command>,
    deadline: Instant,
) {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(cmd) => poller.handle_queued(&cmd, Instant::now()),
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(left);
                break;
            }
        }
    }
}

fn serve(cfg: Config, policy: Policy) -> Result<(), String> {
    let mqtt_cfg = cfg
        .mqtt
        .clone()
        .ok_or("no MQTT broker: set `mqtt.host` or EG4_MQTT_HOST")?;
    log::info(&format!(
        "starting: {} device(s), poll {} s, writes {}{}",
        cfg.devices.len(),
        cfg.poll_interval.as_secs(),
        if policy.allow_writes { "ON" } else { "off" },
        if policy.allow_writes && policy.allow_power_control {
            ", power control ON"
        } else {
            ""
        },
    ));
    let mut channels = Vec::new();
    let mut routes = Vec::new();
    for dev in &cfg.devices {
        let (tx, rx) = mpsc::channel();
        routes.push((Topics::new(&dev.slug), tx));
        channels.push(rx);
    }
    let (base_sink, generation) = mqtt::connect(&mqtt_cfg, routes, policy.allow_writes);

    let mut handles = Vec::new();
    for (dev, rx) in cfg.devices.iter().cloned().zip(channels) {
        let mut sink = base_sink.clone();
        let generation = generation.clone();
        let (poll, slow) = (cfg.poll_interval, cfg.slow_interval);
        let opts = client_opts(&cfg, &dev, policy);
        let prefix = mqtt_cfg.discovery_prefix.clone();
        handles.push(std::thread::spawn(move || {
            let port = open_port_offline(&dev, &rx, OPEN_RETRY, &mut sink, Serial::open);
            let mut poller = Poller::new(
                dev.clone(),
                Client::new(port, opts),
                sink,
                policy,
                &prefix,
                poll,
                slow,
            );
            loop {
                let next = poller.cycle(Instant::now(), generation.load(Ordering::SeqCst));
                reopen_if_failing(&mut poller, &dev, &rx, Serial::open);
                run_commands(&mut poller, &rx, Instant::now() + next);
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::MAX_COMMAND_AGE;
    use crate::modbus::build_write_single;
    use crate::modbus::mock::{Mock, reply};

    struct NoSink;
    impl Sink for NoSink {
        fn publish(&mut self, _: &str, _: &str, _: bool) {}
    }

    fn dev() -> DeviceCfg {
        DeviceCfg {
            name: "Inverter 1".into(),
            slug: "inverter_1".into(),
            port: "/dev/null".into(),
            slave: 1,
        }
    }

    /// Both write gates on: only the queue rules stand between a command and
    /// the port.
    fn poller(port: Mock) -> Poller<Mock, NoSink> {
        let policy = Policy {
            allow_writes: true,
            allow_power_control: true,
        };
        let opts = ClientOptions {
            allow_writes: true,
            attempts: 1,
            timeout: Duration::from_millis(20),
            ..ClientOptions::default()
        };
        Poller::new(
            dev(),
            Client::new(port, opts),
            NoSink,
            policy,
            "homeassistant",
            Duration::from_secs(5),
            Duration::from_secs(600),
        )
    }

    fn cmd(key: &str, payload: &str) -> Command {
        (key.into(), payload.into(), Instant::now().into())
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(1)
    }

    /// The replies to one good write of 335 = 30, and the write frame itself.
    fn eq_time_replies() -> (Vec<Vec<u8>>, Vec<u8>) {
        let write = build_write_single(1, 335, 30, true).unwrap().to_vec();
        (
            vec![reply(1, 3, &[10]), write.clone(), reply(1, 3, &[30])],
            write,
        )
    }

    #[test]
    fn commands_sent_while_the_port_is_closed_never_run() {
        let (tx, rx) = mpsc::channel();
        let (replies, write) = eq_time_replies();
        let mut tries = 0;
        // One command arrives during each try, the successful one included.
        let port = open_port(&dev(), &rx, Duration::from_millis(5), |_| {
            tries += 1;
            tx.send(cmd("remote_switch", "OFF")).unwrap();
            if tries <= 2 {
                Err(Error::Io("open: no such device".into()))
            } else {
                Ok(Mock::new(replies.clone()))
            }
        });
        assert_eq!(tries, 3);
        let mut p = poller(port);
        run_commands(&mut p, &rx, soon());
        // The port works now: a new command goes through, and only that one.
        tx.send(cmd("eq_time", "30")).unwrap();
        run_commands(&mut p, &rx, soon());
        let written = p.into_transport().written;
        assert_eq!(written.len(), 3, "read, write, read back");
        assert_eq!(written[1], write);
    }

    #[test]
    fn a_port_that_does_not_open_marks_the_inverter_offline() {
        #[derive(Default)]
        struct Collect(Vec<(String, String, bool)>);
        impl Sink for Collect {
            fn publish(&mut self, t: &str, p: &str, r: bool) {
                self.0.push((t.into(), p.into(), r));
            }
        }
        let (_tx, rx) = mpsc::channel();
        let mut sink = Collect::default();
        let mut tries = 0;
        open_port_offline(&dev(), &rx, Duration::from_millis(5), &mut sink, |_| {
            tries += 1;
            if tries < 3 {
                Err(Error::Io("open: no such device".into()))
            } else {
                Ok(())
            }
        });
        let on = |topic: &str| -> Vec<_> { sink.0.iter().filter(|m| m.0 == topic).collect() };
        let avail = on("eg4_reader/inverter_1/availability");
        assert_eq!(avail.len(), 3, "said again on every try");
        assert!(avail.iter().all(|m| m.1 == "offline" && m.2), "retained");
        let health = on("eg4_reader/inverter_1/health");
        assert_eq!(health.len(), 3);
        assert!(health.iter().all(|m| m.1.contains(r#""up":"OFF""#)));
    }

    #[test]
    fn a_stale_command_in_the_queue_is_refused_and_a_fresh_one_runs() {
        let (tx, rx) = mpsc::channel();
        let (replies, write) = eq_time_replies();
        let mut p = poller(Mock::new(replies));
        let old = Instant::now()
            .checked_sub(MAX_COMMAND_AGE + Duration::from_secs(1))
            .unwrap();
        tx.send(("remote_switch".into(), "OFF".into(), old.into()))
            .unwrap();
        tx.send(cmd("eq_time", "30")).unwrap();
        run_commands(&mut p, &rx, soon());
        let written = p.into_transport().written;
        assert_eq!(written.len(), 3, "read, write, read back");
        assert_eq!(written[1], write);
    }

    #[test]
    fn commands_queued_on_a_dead_port_do_not_run_after_it_reopens() {
        let (tx, rx) = mpsc::channel();
        let mut p = poller(Mock::new(vec![]));
        for _ in 0..6 {
            p.cycle(Instant::now(), 0);
        }
        assert_eq!(p.consecutive_errors(), 6);
        tx.send(cmd("remote_switch", "OFF")).unwrap();
        reopen_if_failing(&mut p, &dev(), &rx, |_| Ok(Mock::new(vec![])));
        run_commands(&mut p, &rx, soon());
        assert!(p.into_transport().written.is_empty());
    }
}
