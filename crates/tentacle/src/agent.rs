//! The running Tentacle: starts the collectors, runs the pipeline on the
//! main thread, writes what comes out (to the spool and the local warn log,
//! or to the `--out` file), sends heartbeats, saves its state, pings the
//! systemd watchdog, and pushes from its own thread.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::wire::{CollectorState, HEARTBEAT_V, Mode, Urgency};
use kora_core::{DependencyMap, Event, Heartbeat, Severity, Source};

use crate::collectors::systemd::UnitInventory;
use crate::collectors::{
    self, Collector, CollectorChange, CollectorWatch, Cursor, Polled, Raw, Sink, States,
};
use crate::config::{Act, Config};
use crate::keys::DeviceKey;
use crate::out::{Jsonl, Line};
use crate::pipeline::{Out, Pipeline, PipelineState, Settings};
use crate::push::{self, Gate, Https};
use crate::sdnotify::Notify;
use crate::spool::{Kind, Spool};
use crate::util::{Edge, due, now_ms, uptime_s, write_atomic};

/// How the Tentacle was started.
pub struct Options {
    /// The config.
    pub config: Config,
    /// `--out <file>`: write events and plans there instead of pushing.
    pub out: Option<PathBuf>,
    /// Set to stop (SIGTERM, SIGINT).
    pub stop: Arc<AtomicBool>,
}

/// The severity a plan is spooled with (urgent plans are never dropped).
pub fn plan_severity(u: Urgency) -> Severity {
    match u {
        Urgency::Urgent => Severity::Critical,
        Urgency::High => Severity::Error,
        Urgency::Normal => Severity::Warning,
        Urgency::Low => Severity::Notice,
    }
}

fn log(msg: &str) {
    eprintln!("tentacle: {msg}");
}

/// After a stop request the Tentacle takes queued events for at most this
/// long, then saves its cursors and exits (FT-1264). What it leaves in the
/// queue is read again on the next start: the journal and kernel cursors
/// only move past events that were taken.
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(2);

/// If the orderly shutdown has not finished this long after the stop
/// request, a guard thread flushes the spool (if it can) and exits, so the
/// process always ends inside the unit's `TimeoutStopSec=20`.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(8);

/// The most time one pass of the main loop spends taking events, so a flood
/// never keeps it from looking at the stop flag.
const LOOP_DRAIN: Duration = Duration::from_millis(500);

/// Exit the process if the shutdown after `stop` outlasts [`SHUTDOWN_GRACE`].
/// `done` is set when `run` finishes.
fn spawn_stop_guard(
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    spool: Option<Arc<Mutex<Spool>>>,
    grace: Duration,
) {
    let _ = std::thread::Builder::new()
        .name("tentacle-stop-guard".into())
        .spawn(move || {
            let tick = Duration::from_millis(100);
            while !stop.load(Ordering::Relaxed) {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(tick);
            }
            let began = std::time::Instant::now();
            while began.elapsed() < grace {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(tick);
            }
            log(&format!(
                "shutdown took more than {}s; flushing the spool and exiting now",
                grace.as_secs()
            ));
            if let Some(sp) = &spool
                && let Ok(mut s) = sp.try_lock()
            {
                s.sync();
            }
            std::process::exit(0);
        });
}

enum Sinks {
    Live {
        spool: Arc<Mutex<Spool>>,
        warn_log: Option<Jsonl>,
    },
    File(Jsonl),
}

impl Sinks {
    fn put(&mut self, o: &Out) {
        match (self, o) {
            (Sinks::File(f), Out::Event(e)) => {
                if let Err(x) = f.write(&Line::Event { event: e }) {
                    log(&x);
                }
            }
            (Sinks::File(f), Out::WouldHave(w)) => {
                if let Err(x) = f.write(&Line::WouldHave { would_have: w }) {
                    log(&x);
                }
            }
            (Sinks::Live { spool, .. }, Out::Event(e)) => {
                if let Ok(v) = serde_json::to_value(e)
                    && let Ok(mut s) = spool.lock()
                    && let Err(x) = s.push(Kind::Event, e.severity, v)
                {
                    log(&x);
                }
            }
            (Sinks::Live { spool, warn_log }, Out::WouldHave(w)) => {
                if let Some(l) = warn_log.as_mut()
                    && let Err(x) = l.write(&Line::WouldHave { would_have: w })
                {
                    log(&x);
                }
                if let Ok(v) = serde_json::to_value(w)
                    && let Ok(mut s) = spool.lock()
                    && let Err(x) = s.push(Kind::WouldHave, plan_severity(w.urgency), v)
                {
                    log(&x);
                }
            }
        }
    }

    fn heartbeat(&mut self, hb: &Heartbeat, slot: &Mutex<Vec<Heartbeat>>) {
        match self {
            Sinks::File(f) => {
                if let Err(x) = f.write(&Line::Heartbeat { heartbeat: hb }) {
                    log(&x);
                }
            }
            Sinks::Live { .. } => {
                if let Ok(mut s) = slot.lock() {
                    s.push(hb.clone());
                    let extra = s.len().saturating_sub(push::MAX_HEARTBEATS);
                    s.drain(..extra);
                }
            }
        }
    }

    fn spool_stats(&self) -> (u64, u64, u64) {
        match self {
            Sinks::Live { spool, .. } => spool
                .lock()
                .map(|s| (s.depth(), s.dropped + s.dropped_hard, s.fill_pct()))
                .unwrap_or((0, 0, 0)),
            Sinks::File(_) => (0, 0, 0),
        }
    }

    fn parked_and_held(&self) -> (u64, u64) {
        match self {
            Sinks::Live { spool, .. } => spool
                .lock()
                .map(|s| (s.parked().count() as u64, s.held_shapes().len() as u64))
                .unwrap_or((0, 0)),
            Sinks::File(_) => (0, 0),
        }
    }

    fn dropped_hard(&self) -> u64 {
        match self {
            Sinks::Live { spool, .. } => spool.lock().map(|s| s.dropped_hard).unwrap_or(0),
            Sinks::File(_) => 0,
        }
    }

    fn sync(&self) {
        if let Sinks::Live { spool, .. } = self
            && let Ok(mut s) = spool.lock()
        {
            s.sync();
        }
    }
}

fn self_event(device: &str, sev: Severity, msg: String) -> Event {
    Event::new(device, Source::App, now_ms(), sev, msg).with_field("component", "tentacle")
}

fn read_cursors(dir: &Path) -> (Option<String>, Option<(String, u64)>) {
    let j = std::fs::read_to_string(dir.join("journal.cursor"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() < 1024 && !s.contains('\n'));
    let k = std::fs::read_to_string(dir.join("kmsg.cursor"))
        .ok()
        .and_then(|s| {
            let (b, n) = s.trim().split_once(' ')?;
            Some((b.to_string(), n.parse().ok()?))
        });
    (j, k)
}

/// The startup log line: device, mode, collectors, and what the journal
/// filter holds (from the same constructor the journal collector uses).
fn started_line(cfg: &Config, names: &[&str]) -> String {
    format!(
        "started: device {}, {} mode, collectors {}, {}",
        cfg.device,
        cfg.mode.as_str(),
        names.join(","),
        collectors::quiet::Quiet::from_config(
            &cfg.collectors.journal,
            cfg.platform == crate::config::Platform::HaApp
        )
        .summary()
    )
}

/// The journal filter: on a Linux system it also learns which units are
/// meant to end. A Home Assistant app sees only its container's unit files,
/// not the host's, so there they stay unknown.
fn journal_quiet(cfg: &Config, units: Option<UnitInventory>) -> collectors::quiet::Quiet {
    let ha_app = cfg.platform == crate::config::Platform::HaApp;
    let mut q = collectors::quiet::Quiet::from_config(&cfg.collectors.journal, ha_app);
    if !ha_app {
        q = q.with_timer_jobs(crate::update_quiet::TimerJobs::new(
            crate::update_quiet::default_unit_dirs(),
            Duration::from_secs(60),
        ));
        if let Some(inv) = units {
            q = q.with_inventory(inv);
        }
    }
    q
}

fn build_collectors(
    cfg: &Config,
    state_dir: &Path,
    journal_cursor: Option<String>,
    kmsg_resume: Option<(String, u64)>,
    units: Option<UnitInventory>,
    facts: crate::probe::Facts,
) -> Vec<(Box<dyn Collector>, u32)> {
    let c = &cfg.collectors;
    let kmsg_live = Arc::new(AtomicBool::new(false));
    let secs = |o: Option<u64>, d: u64| Duration::from_secs(o.unwrap_or(d).max(1));
    let mut v: Vec<(Box<dyn Collector>, u32)> = Vec::new();
    if c.kmsg.enabled {
        let mut k = collectors::kmsg::Kmsg::new(
            PathBuf::from(&c.kmsg.path),
            cfg.proc_root.clone(),
            kmsg_resume,
            Arc::clone(&kmsg_live),
        );
        if c.kmsg.rollup_firewall {
            k = k.with_firewall_rollup(c.kmsg.firewall_window_s);
        }
        v.push((Box::new(k), c.kmsg.max_events_per_min));
    }
    if c.journal.enabled {
        v.push((
            Box::new(
                collectors::journal::Journal::new(
                    c.journal.journalctl.clone(),
                    c.journal.directory.clone(),
                    journal_cursor,
                    Arc::clone(&kmsg_live),
                )
                .with_quiet(journal_quiet(cfg, units.clone()))
                .with_rollup(collectors::rollup::Rollup::new(
                    c.journal.rollup_lines.clone(),
                    c.journal.rollup_tracebacks,
                    c.journal.rollup_window_s,
                )),
            ),
            c.journal.max_events_per_min,
        ));
    }
    if c.udev.enabled {
        v.push((
            Box::new(collectors::udev::Udev::new(c.udev.subsystems.clone())),
            c.udev.max_events_per_min,
        ));
    }
    if c.systemd.enabled {
        v.push((
            Box::new(Polled({
                let sd = collectors::systemd::Systemd::new(
                    c.systemd.systemctl.clone(),
                    secs(c.systemd.interval_s, 30),
                    c.systemd.restart_threshold,
                    Duration::from_secs(c.systemd.restart_window_s.max(60)),
                );
                let sd = sd.with_facts(facts.clone());
                match units {
                    Some(inv) => sd.with_inventory(inv),
                    None => sd,
                }
            })),
            c.systemd.max_events_per_min,
        ));
    }
    if c.docker.enabled {
        v.push((
            Box::new(collectors::docker::Docker::new(c.docker.socket.clone())),
            c.docker.max_events_per_min,
        ));
    }
    if c.smart.enabled {
        v.push((
            Box::new(Polled(collectors::smart::Smart::new(
                c.smart.smartctl.clone(),
                c.smart.devices.clone(),
                secs(c.smart.interval_s, 6 * 3600),
            ))),
            c.smart.max_events_per_min,
        ));
    }
    if c.metrics.enabled {
        v.push((
            Box::new(Polled(collectors::metrics::Metrics::new(
                cfg.proc_root.clone(),
                cfg.sys_root.clone(),
                secs(c.metrics.interval_s, 60),
                Duration::from_secs(c.metrics.disk_sample_s),
                c.metrics.temp_warn_c,
            ))),
            c.metrics.max_events_per_min,
        ));
    }
    if c.packages.enabled {
        v.push((
            Box::new(Polled(
                collectors::packages::Packages::new(
                    PathBuf::from("/"),
                    cfg.proc_root.clone(),
                    secs(c.packages.interval_s, 6 * 3600),
                )
                .with_facts(facts)
                .with_memory(state_dir.join("packages.facts")),
            )),
            c.packages.max_events_per_min,
        ));
    }
    if c.pi.enabled {
        v.push((
            Box::new(collectors::pi::Pi::new(
                cfg.sys_root.clone(),
                secs(c.pi.interval_s, 60),
            )),
            c.pi.max_events_per_min,
        ));
    }
    if c.network.enabled {
        let mut names = c.network.dns_names.clone();
        if names.is_empty()
            && let Some(h) = cfg
                .kora
                .as_ref()
                .and_then(|k| crate::config::url_host(&k.url))
            && h.parse::<std::net::IpAddr>().is_err()
            && h != "localhost"
        {
            names.push(h);
        }
        v.push((
            Box::new(Polled(collectors::network::Network::new(
                cfg.proc_root.clone(),
                secs(c.network.interval_s, 120),
                names,
                c.network.gateway_ports.clone(),
                c.network.clock_max_offset_ms,
            ))),
            c.network.max_events_per_min,
        ));
    }
    if c.apps.enabled {
        let a = &c.apps;
        v.push((
            Box::new(Polled(collectors::apps::Apps::new(
                secs(a.interval_s, 60),
                a.jellyfin_url.clone(),
                a.jellyfin_api_key_file.clone(),
                a.gluetun_url.clone(),
                a.gluetun_api_key_file.clone(),
                a.qbittorrent_url.clone(),
                Box::new(collectors::apps::Http::default()),
            ))),
            a.max_events_per_min,
        ));
    }
    if c.supervisor.enabled {
        let s = &c.supervisor;
        v.push((
            Box::new(Polled(collectors::supervisor::Supervisor::new(
                secs(s.interval_s, 300),
                s.token_env.clone(),
                s.backup_max_age_days,
                Box::new(collectors::supervisor::Http::default()),
            ))),
            s.max_events_per_min,
        ));
    }
    if c.oslog.enabled {
        v.push((
            Box::new(collectors::oslog::Oslog::new(
                c.oslog.path.clone(),
                secs(c.oslog.interval_s, 2),
                Some(state_dir.join("oslog.cursor")),
            )),
            c.oslog.max_events_per_min,
        ));
    }
    if c.mac_metrics.enabled {
        v.push((
            Box::new(Polled(collectors::mac_metrics::MacMetrics::new(
                secs(c.mac_metrics.interval_s, 60),
                c.mac_metrics.mounts.clone(),
            ))),
            c.mac_metrics.max_events_per_min,
        ));
    }
    if c.mac_power.enabled {
        v.push((
            Box::new(Polled(collectors::mac_power::MacPower::new(
                secs(c.mac_power.interval_s, 900),
                c.mac_power.service_capacity_pct,
            ))),
            c.mac_power.max_events_per_min,
        ));
    }
    if c.mac_system.enabled {
        v.push((
            Box::new(Polled(collectors::mac_system::MacSystem::new(
                secs(c.mac_system.interval_s, 300),
                c.mac_system.launchd_labels.clone(),
                c.mac_system.restart_threshold,
                Duration::from_secs(c.mac_system.restart_window_s),
            ))),
            c.mac_system.max_events_per_min,
        ));
    }
    v
}

struct PushCtx {
    pusher: push::Pusher,
    device: String,
    act: Act,
    act_socket: String,
    modes: BTreeMap<String, Mode>,
    /// The `tentacle-act` runs in flight (at most [`push::MAX_ACT_IN_FLIGHT`]).
    act_slots: push::ActSlots,
}

fn set_push_state(states: &States, ok: bool, err: Option<String>) {
    if let Ok(mut m) = states.lock() {
        let s = m.entry("push".to_string()).or_insert(CollectorState {
            ok: true,
            last_event_ms: None,
            error: None,
        });
        s.ok = ok;
        if ok {
            s.last_event_ms = Some(now_ms());
        }
        s.error = err;
    }
}

fn spool_event(spool: &Mutex<Spool>, e: &Event) {
    if let Ok(v) = serde_json::to_value(e)
        && let Ok(mut s) = spool.lock()
        && let Err(x) = s.push(Kind::Event, e.severity, v)
    {
        log(&x);
    }
}

fn spawn_pusher(
    mut ctx: PushCtx,
    spool: Arc<Mutex<Spool>>,
    states: States,
    stop: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tentacle-push".into())
        .spawn(move || {
            let mut plog = push::PushLog::default();
            while !stop.load(Ordering::Relaxed) {
                let mut events = Vec::new();
                let now = now_ms();
                let step = ctx.pusher.step(&spool, now, &mut events);
                for e in &events {
                    spool_event(&spool, e);
                }
                match step {
                    push::Step::Idle => std::thread::sleep(Duration::from_millis(500)),
                    push::Step::Waiting => std::thread::sleep(Duration::from_millis(200)),
                    push::Step::Delivered { orders, .. } => {
                        if let Some(line) = plog.delivered(now) {
                            log(&line);
                        }
                        set_push_state(&states, true, None);
                        for order in orders.iter().take(16) {
                            handle_order(&ctx, order, &spool);
                        }
                    }
                    push::Step::Retry(why) | push::Step::Dropped(why) | push::Step::Parked(why) => {
                        if let Some(line) = plog.failed(now, &why) {
                            log(&line);
                        }
                        set_push_state(&states, false, Some(why));
                    }
                    // Each wait is long, so each one gets its line.
                    push::Step::ProbeRefused(why) => log(&why),
                    push::Step::Heartbeat { orders } => {
                        for order in orders.iter().take(16) {
                            handle_order(&ctx, order, &spool);
                        }
                    }
                    push::Step::Refused(state) => {
                        let why = format!("Kora does not take this device yet ({state})");
                        if let Some(line) = plog.failed(now, &why) {
                            log(&line);
                        }
                        set_push_state(&states, false, Some(format!("Kora: {state}")));
                    }
                }
            }
        })
}

fn handle_order(ctx: &PushCtx, order: &kora_core::Order, spool: &Arc<Mutex<Spool>>) {
    let id: String = order.id.chars().take(64).collect();
    match push::gate(order, ctx.act, &ctx.modes) {
        Gate::Ignore(why) => {
            let e = self_event(
                &ctx.device,
                Severity::Notice,
                format!("order {id} ignored: {why}"),
            )
            .with_field("order", id.clone())
            .with_field(
                "playbook",
                order.playbook.chars().take(64).collect::<String>(),
            );
            if let Ok(v) = serde_json::to_value(&e)
                && let Ok(mut s) = spool.lock()
            {
                let _ = s.push(Kind::Event, e.severity, v);
            }
        }
        Gate::Run => {
            // At most MAX_ACT_IN_FLIGHT at once; the rest are refused (not
            // queued: an order waiting its turn could expire or pile up).
            let Some(slot) = ctx.act_slots.try_take() else {
                let e = self_event(
                    &ctx.device,
                    Severity::Warning,
                    format!(
                        "order {id} not run: {} tentacle-act runs already in flight",
                        push::MAX_ACT_IN_FLIGHT
                    ),
                )
                .with_field("order", id.clone());
                spool_event(spool, &e);
                return;
            };
            // On its own thread: an order may take a long time and must not
            // hold up pushing. The slot is freed when the thread ends.
            let socket = ctx.act_socket.clone();
            let device = ctx.device.clone();
            let order = order.clone();
            let spool = Arc::clone(spool);
            let spawned = std::thread::Builder::new()
                .name("tentacle-act".into())
                .spawn(move || {
                    let _slot = slot;
                    let result = push::run_act(&socket, &order, push::ACT_TIMEOUT);
                    let ok = result
                        .get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    // Kora's batch has no act results yet: report as an event.
                    let why: String = result
                        .get("refused")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .chars()
                        .take(200)
                        .collect();
                    let id: String = order.id.chars().take(64).collect();
                    let e = self_event(
                        &device,
                        if ok {
                            Severity::Notice
                        } else {
                            Severity::Error
                        },
                        if ok {
                            format!("order {id} ran")
                        } else {
                            format!("order {id} failed or was refused: {why}")
                        },
                    )
                    .with_field("order", id.clone());
                    spool_event(&spool, &e);
                });
            if spawned.is_err() {
                log("cannot start the tentacle-act thread");
            }
        }
    }
}

/// Run until stopped.
pub fn run(opts: Options) -> Result<(), String> {
    let cfg = opts.config;
    let stop = opts.stop;
    let started = now_ms();
    let out_mode = opts.out.is_some();
    // --out mode keeps its state in a fresh temporary directory, so it
    // never disturbs a Tentacle installed on the same machine.
    let state_dir = if out_mode {
        std::env::temp_dir().join(format!("tentacle-out-{}", std::process::id()))
    } else {
        cfg.state_dir.clone()
    };
    std::fs::create_dir_all(&state_dir)
        .map_err(|e| format!("state dir {}: {}", state_dir.display(), e.kind()))?;

    let deps = match &cfg.dependency_map {
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| format!("dependency map {}: {}", p.display(), e.kind()))?;
            DependencyMap::parse(&text).map_err(|e| e.to_string())?
        }
        None => DependencyMap::default(),
    };
    // FT-1354: the unit list the systemd collector keeps, read for every
    // plan. A list older than three polls (and at least five minutes) is
    // stale. A Mac has no systemd and is never acted on.
    let units = (cfg.platform != crate::config::Platform::Macos).then(|| {
        let poll_s =
            i64::try_from(cfg.collectors.systemd.interval_s.unwrap_or(30).max(1)).unwrap_or(30);
        UnitInventory::new(((poll_s * 3 + 60).max(300)) * 1000)
    });
    // FT-1367: answers to the confirm checks, read from this device. A Mac
    // is never acted on and has no systemd or Docker to ask.
    let facts = crate::probe::Facts::default();
    let prober = (cfg.platform != crate::config::Platform::Macos).then(|| {
        crate::probe::Prober::new(
            crate::probe::ProbeCfg {
                systemctl: cfg.collectors.systemd.systemctl.clone(),
                docker_socket: PathBuf::from(&cfg.collectors.docker.socket),
                root: PathBuf::from("/"),
                proc_root: cfg.proc_root.clone(),
                sys_root: cfg.sys_root.clone(),
            },
            facts.clone(),
        )
    });
    let mut unit_reporter = units.clone().map(crate::unit_report::UnitReporter::new);
    let settings = Settings {
        device: cfg.device.clone(),
        roles: cfg.roles.clone(),
        deps,
        mode: cfg.mode,
        dedup_window_ms: i64::try_from(cfg.pipeline.dedup_window_s.saturating_mul(1000))
            .unwrap_or(30_000),
        warmup_ms: i64::try_from(cfg.pipeline.new_template_warmup_s.saturating_mul(1000))
            .unwrap_or(i64::MAX),
        trend_threshold: cfg.pipeline.trend_threshold_pct,
        disk_full_pct: if cfg.platform == crate::config::Platform::Macos {
            cfg.collectors.mac_metrics.disk_warn_pct
        } else {
            cfg.collectors.metrics.disk_warn_pct
        },
        trend_horizon_ms: i64::try_from(cfg.pipeline.trend_horizon_h.saturating_mul(3_600_000))
            .unwrap_or(i64::MAX),
        // Every event from a Mac says so (FT-832 item 4).
        os: (cfg.platform == crate::config::Platform::Macos).then(|| "macos".to_string()),
        units: units.clone(),
        update_marker: Some(crate::update_quiet::DEFAULT_MARKER.into()),
        // a Mac has no /run: its root-owned run folder is /var/run
        planned_marker: Some(
            if cfg.platform == crate::config::Platform::Macos {
                crate::planned_marker::MACOS_MARKER
            } else {
                crate::planned_marker::DEFAULT_MARKER
            }
            .into(),
        ),
        planned_owner: crate::planned_marker::Owner::Root,
        unit_dirs: crate::update_quiet::default_unit_dirs(),
        prober,
        sys_root: Some("/sys".into()),
    };
    let mut pipeline = Pipeline::new(settings, started)?;
    let state_file = state_dir.join("pipeline.json");
    if !out_mode && let Ok(text) = std::fs::read_to_string(&state_file) {
        match serde_json::from_str::<PipelineState>(&text) {
            Ok(st) => {
                for p in pipeline.restore(st) {
                    log(&p);
                }
            }
            Err(_) => log("pipeline state does not parse; starting fresh"),
        }
    }
    for (what, secs) in [
        ("memory", cfg.collectors.metrics.interval_s.unwrap_or(60)),
        ("disk", cfg.collectors.metrics.disk_sample_s),
    ] {
        if cfg.collectors.metrics.enabled
            && let Some(p) = crate::pipeline::trend_sampling_problem(what, secs)
        {
            log(&p);
        }
    }
    let modes = pipeline.playbook_modes();

    let states: States = Arc::new(Mutex::new(BTreeMap::new()));
    let hb_slot: Arc<Mutex<Vec<Heartbeat>>> = Arc::new(Mutex::new(Vec::new()));
    let mut sinks = match &opts.out {
        Some(p) => Sinks::File(Jsonl::open(p, 0)?),
        None => {
            let spool = Arc::new(Mutex::new(Spool::open(
                &state_dir.join("spool"),
                cfg.spool.max_bytes,
            )?));
            let warn_log = match Jsonl::open(&cfg.log_dir.join("would-have.jsonl"), 8 * 1024 * 1024)
            {
                Ok(j) => Some(j),
                Err(e) => {
                    log(&format!("no local warn log: {e}"));
                    None
                }
            };
            let (key, created) = DeviceKey::for_config(&state_dir, cfg.key_file.as_deref())?;
            if created {
                log(&format!(
                    "made a new device key; public key for enrolment: {} (fingerprint {})",
                    key.public_hex(),
                    key.fingerprint()
                ));
            } else {
                log(&format!(
                    "device public key: {} (fingerprint {})",
                    key.public_hex(),
                    key.fingerprint()
                ));
            }
            match &cfg.kora {
                Some(k) => {
                    let ca = match &k.ca_file {
                        Some(p) => Some(
                            std::fs::read(p).map_err(|e| format!("kora.ca_file: {}", e.kind()))?,
                        ),
                        None => None,
                    };
                    let transport =
                        Https::new(&k.url, Duration::from_secs(k.timeout_s), ca.as_deref())?;
                    let mut pusher = push::Pusher::new(
                        Box::new(transport),
                        key,
                        &cfg.device,
                        k.batch_max,
                        Duration::from_secs(k.max_backoff_s),
                    );
                    pusher.heartbeats = Arc::clone(&hb_slot);
                    spawn_pusher(
                        PushCtx {
                            pusher,
                            device: cfg.device.clone(),
                            act: cfg.act,
                            act_socket: cfg.act_socket.clone(),
                            modes,
                            act_slots: push::ActSlots::new(push::MAX_ACT_IN_FLIGHT),
                        },
                        Arc::clone(&spool),
                        Arc::clone(&states),
                        Arc::clone(&stop),
                    )
                    .map_err(|e| format!("push thread: {}", e.kind()))?;
                }
                None => log("no [kora] in the config: spooling only"),
            }
            Sinks::Live { spool, warn_log }
        }
    };

    let (journal_cursor, kmsg_resume) = if out_mode {
        (None, None)
    } else {
        read_cursors(&state_dir)
    };
    let (tx, rx) = sync_channel::<Raw>(4096);
    let queue_full = Arc::new(AtomicU64::new(0));
    let list = build_collectors(&cfg, &state_dir, journal_cursor, kmsg_resume, units, facts);
    let mut names = Vec::new();
    let mut held = Vec::new();
    for (c, budget) in list {
        held.extend(c.on_stop());
        let name = c.name();
        names.push(name);
        let sink = Sink::new(
            name,
            &cfg.device,
            budget,
            tx.clone(),
            Arc::clone(&stop),
            Arc::clone(&states),
            Arc::clone(&queue_full),
        );
        sink.set_ok();
        collectors::spawn(c, sink).map_err(|e| format!("collector {name}: {}", e.kind()))?;
    }
    drop(tx);

    let done = Arc::new(AtomicBool::new(false));
    spawn_stop_guard(
        Arc::clone(&stop),
        Arc::clone(&done),
        match &sinks {
            Sinks::Live { spool, .. } => Some(Arc::clone(spool)),
            Sinks::File(_) => None,
        },
        SHUTDOWN_GRACE,
    );
    let notify = Notify::from_env();
    notify.ready(&format!(
        "{} collectors, {} mode",
        names.len(),
        cfg.mode.as_str()
    ));
    log(&started_line(&cfg, &names));
    for o in pipeline.process(
        self_event(
            &cfg.device,
            Severity::Info,
            format!("tentacle started ({} mode)", cfg.mode.as_str()),
        )
        .with_field("version", crate::VERSION)
        .with_field("mode", cfg.mode.as_str()),
        now_ms(),
    ) {
        sinks.put(&o);
    }

    let mut lp = Loop {
        device: cfg.device.clone(),
        hb_every_ms: cfg.kora.as_ref().map_or(60_000, |k| {
            i64::try_from(k.heartbeat_s).unwrap_or(60) * 1000
        }),
        hb_seq: 0,
        last_hb_ms: 0,
        last_tick_ms: 0,
        last_cursor_save_ms: now_ms(),
        last_state_save_ms: now_ms(),
        last_state_hash: 0,
        last_watchdog_ms: 0,
        watch: CollectorWatch::default(),
        spool_edge: Edge::default(),
        last_queue_full: 0,
        last_dropped_hard: 0,
        journal_cursor: None,
        kmsg_cursor: None,
        cursors_dirty: false,
    };
    let proc_root = cfg.proc_root.clone();
    while !stop.load(Ordering::Relaxed) {
        lp.drain(&rx, &mut pipeline, &mut sinks);
        let now = now_ms();
        if let Some(every) = notify.watchdog_every()
            && due(
                now,
                lp.last_watchdog_ms,
                i64::try_from(every.as_millis()).unwrap_or(10_000),
            )
        {
            notify.watchdog();
            lp.last_watchdog_ms = now;
        }
        if due(now, lp.last_tick_ms, 1000) {
            lp.last_tick_ms = now;
            for o in pipeline.tick(now) {
                sinks.put(&o);
            }
            for e in lp.self_checks(&states, &sinks, &queue_full, now) {
                for o in pipeline.process(e, now) {
                    sinks.put(&o);
                }
            }
        }
        if due(now, lp.last_hb_ms, lp.hb_every_ms) {
            lp.last_hb_ms = now;
            lp.hb_seq += 1;
            let (depth, dropped, _) = sinks.spool_stats();
            let (parked, held) = sinks.parked_and_held();
            let hb = Heartbeat {
                v: HEARTBEAT_V,
                device: cfg.device.clone(),
                time_ms: now,
                seq: lp.hb_seq,
                tentacle_version: crate::VERSION.to_string(),
                interval_ms: lp.hb_every_ms,
                uptime_s: uptime_s(&proc_root).map_or(0, |u| u as u64),
                spool_depth: depth,
                spool_dropped: dropped,
                parked,
                held,
                collectors: states.lock().map(|m| m.clone()).unwrap_or_default(),
                units: unit_reporter.as_mut().and_then(|r| r.report(now)),
            };
            sinks.heartbeat(&hb, &hb_slot);
            notify.status(&format!(
                "{} events in, {} would-haves, spool {depth}",
                pipeline.stats.events_in, pipeline.stats.would_haves
            ));
        }
        if !out_mode && lp.cursors_dirty && due(now, lp.last_cursor_save_ms, 5000) {
            lp.save_cursors(&state_dir);
            lp.last_cursor_save_ms = now;
            sinks.sync();
        }
        if !out_mode && (pipeline.take_unsaved() || due(now, lp.last_state_save_ms, 300_000)) {
            save_state(&pipeline, &state_file, &mut lp.last_state_hash);
            lp.last_state_save_ms = now;
        }
    }
    notify.stopping();
    // Take what is already queued, then close every window.
    if !lp.drain_now(&rx, &mut pipeline, &mut sinks, SHUTDOWN_DRAIN) {
        log("stop: events still queued; they are read again on the next start");
    }
    // FT-1565: a die held back for a recreate is sent now, not lost.
    for e in held.iter().flat_map(|take| take()) {
        for o in pipeline.process(e, now_ms()) {
            sinks.put(&o);
        }
    }
    for o in pipeline.flush(now_ms()) {
        sinks.put(&o);
    }
    if out_mode {
        let _ = std::fs::remove_dir_all(&state_dir);
    } else {
        lp.save_cursors(&state_dir);
        save_state(&pipeline, &state_file, &mut lp.last_state_hash);
        sinks.sync();
    }
    log("stopped");
    done.store(true, Ordering::Relaxed);
    Ok(())
}

/// Save the pipeline state, unless it is the same as what was saved last
/// (`last` is a hash of that): an SD card is spared a rewrite every five
/// minutes when nothing changed (FT-1362).
fn save_state(p: &Pipeline, path: &Path, last: &mut u64) {
    use std::hash::{Hash, Hasher};
    match p
        .state()
        .and_then(|s| serde_json::to_vec(&s).map_err(|e| e.to_string()))
    {
        Ok(bytes) => {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut h);
            let now = h.finish();
            if now == *last && path.exists() {
                return;
            }
            if let Err(e) = write_atomic(path, &bytes, 0o600) {
                log(&e);
            } else {
                *last = now;
            }
        }
        Err(e) => log(&format!("cannot save the pipeline state: {e}")),
    }
}

struct Loop {
    device: String,
    hb_every_ms: i64,
    hb_seq: u64,
    last_hb_ms: i64,
    last_tick_ms: i64,
    last_cursor_save_ms: i64,
    last_state_save_ms: i64,
    /// Hash of the pipeline state last written.
    last_state_hash: u64,
    last_watchdog_ms: i64,
    watch: CollectorWatch,
    spool_edge: Edge,
    last_queue_full: u64,
    last_dropped_hard: u64,
    journal_cursor: Option<String>,
    kmsg_cursor: Option<(String, u64)>,
    cursors_dirty: bool,
}

impl Loop {
    fn take(&mut self, raw: Raw, pipeline: &mut Pipeline, sinks: &mut Sinks) {
        for o in pipeline.process(raw.event, now_ms()) {
            sinks.put(&o);
        }
        match raw.cursor {
            Some(Cursor::Journal(c)) => {
                self.journal_cursor = Some(c);
                self.cursors_dirty = true;
            }
            Some(Cursor::Kmsg { boot, seq }) => {
                self.kmsg_cursor = Some((boot, seq));
                self.cursors_dirty = true;
            }
            None => {}
        }
    }

    fn drain(&mut self, rx: &Receiver<Raw>, pipeline: &mut Pipeline, sinks: &mut Sinks) {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(raw) => self.take(raw, pipeline, sinks),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
        }
        let until = std::time::Instant::now() + LOOP_DRAIN;
        for _ in 0..1000 {
            match rx.try_recv() {
                Ok(raw) => self.take(raw, pipeline, sinks),
                Err(_) => break,
            }
            if std::time::Instant::now() >= until {
                break;
            }
        }
    }

    /// Take what is queued, for at most `limit` (a flood must not hold up
    /// the stop). True when the queue was emptied.
    fn drain_now(
        &mut self,
        rx: &Receiver<Raw>,
        pipeline: &mut Pipeline,
        sinks: &mut Sinks,
        limit: Duration,
    ) -> bool {
        let until = std::time::Instant::now() + limit;
        for _ in 0..10_000 {
            match rx.try_recv() {
                Ok(raw) => self.take(raw, pipeline, sinks),
                Err(_) => return true,
            }
            if std::time::Instant::now() >= until {
                return false;
            }
        }
        false
    }

    fn save_cursors(&mut self, dir: &Path) {
        if let Some(c) = &self.journal_cursor
            && let Err(e) = write_atomic(&dir.join("journal.cursor"), c.as_bytes(), 0o600)
        {
            log(&e);
        }
        if let Some((b, s)) = &self.kmsg_cursor
            && let Err(e) = write_atomic(
                &dir.join("kmsg.cursor"),
                format!("{b} {s}").as_bytes(),
                0o600,
            )
        {
            log(&e);
        }
        self.cursors_dirty = false;
    }

    /// The Tentacle watching itself: stalled collectors, the spool
    /// filling, the queue overflowing.
    fn self_checks(
        &mut self,
        states: &States,
        sinks: &Sinks,
        queue_full: &AtomicU64,
        now: i64,
    ) -> Vec<Event> {
        let mut out = Vec::new();
        let snapshot = states.lock().map(|m| m.clone()).unwrap_or_default();
        for change in self.watch.look(&snapshot, now) {
            let (severity, name, message) = match change {
                CollectorChange::Stalled { name, why } => {
                    let m = format!("collector {name} stalled: {why}");
                    (Severity::Error, name, m)
                }
                CollectorChange::Running { name } => {
                    let m = format!("collector {name} running again");
                    (Severity::Notice, name, m)
                }
            };
            out.push(self_event(&self.device, severity, message).with_field("collector", name));
        }
        let (_, _, pct) = sinks.spool_stats();
        if pct >= 80 {
            if self.spool_edge.bad(now, 3_600_000) {
                out.push(
                    self_event(
                        &self.device,
                        Severity::Warning,
                        format!("spool at {pct}% full"),
                    )
                    .with_field("spool_pct", pct.to_string()),
                );
            }
        } else {
            self.spool_edge.good();
        }
        let hard = sinks.dropped_hard();
        if hard > self.last_dropped_hard {
            out.push(self_event(
                &self.device,
                Severity::Critical,
                format!(
                    "spool over its hard ceiling: {} items dropped, critical ones included",
                    hard - self.last_dropped_hard
                ),
            ));
            self.last_dropped_hard = hard;
        }
        let lost = queue_full.load(Ordering::Relaxed);
        if lost > self.last_queue_full {
            out.push(self_event(
                &self.device,
                Severity::Warning,
                format!(
                    "pipeline queue full: {} events lost",
                    lost - self.last_queue_full
                ),
            ));
            self.last_queue_full = lost;
        }
        out
    }
}

#[cfg(test)]
mod started_line_tests {
    use super::*;

    #[test]
    fn the_started_line_says_what_the_journal_filter_holds_and_no_address() {
        let cfg = Config::parse(
            "device = \"DV-0\"\nplatform = \"ha_app\"\n[collectors.journal]\n\
             quiet_ssh_sources = [\"192.0.2.10\"]\n",
        )
        .unwrap();
        let line = started_line(&cfg, &["journal", "metrics"]);
        assert_eq!(
            line,
            format!(
                "started: device DV-0, {} mode, collectors journal,metrics, quiet: ha_app=yes ssh_sources=1",
                cfg.mode.as_str()
            )
        );
        assert!(!line.contains("192.0.2"));
        // Still routine to the app's own rule.
        let q = collectors::quiet::Quiet::default().with_ha_app(true);
        let e = kora_core::Event::new(
            "DV-0",
            kora_core::Source::Journal,
            1,
            kora_core::Severity::Error,
            format!("tentacle: {line}"),
        )
        .with_field("identifier", "app_20a8162f_flynnos_tentacle");
        assert!(q.drops(&e));

        let plain = Config::parse("device = \"DV-0\"\n").unwrap();
        assert!(started_line(&plain, &[]).ends_with("quiet: ha_app=no ssh_sources=0"));
    }
}
