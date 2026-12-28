//! The running Tentacle: starts the collectors, runs the pipeline on the
//! main thread, writes what comes out (to the spool and the local warn log,
//! or to the `--out` file), sends heartbeats, saves its state, pings the
//! systemd watchdog, and pushes from its own thread.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use kora_core::wire::{CollectorState, HEARTBEAT_V, Mode, Urgency};
use kora_core::{DependencyMap, Event, Heartbeat, Severity, Source};

use crate::collectors::systemd::UnitInventory;
use crate::collectors::told::Receipt;
use crate::collectors::{
    self, Collector, CollectorChange, CollectorWatch, Cursor, Polled, Raw, Sink, States,
};
use crate::config::{Act, Config};
use crate::keys::DeviceKey;
use crate::order::Order;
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

/// What [`log`] wrote, for the tests of the loops that only log.
#[cfg(test)]
static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn log(msg: &str) {
    #[cfg(test)]
    if let Ok(mut l) = LOGGED.lock() {
        l.push(msg.to_string());
    }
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
                let _ = s.sync();
            }
            std::process::exit(0);
        });
}

/// Most items kept in memory while the spool cannot be written. Nothing is
/// taken from the collectors then, so only the Tentacle's own findings add
/// to these.
const HELD_MAX: usize = 512;
/// How often a spool that could not be written is tried again.
const HELD_RETRY_MS: i64 = 1000;
/// How often the log says the spool still cannot be written.
const STUCK_REMIND_MS: i64 = 10 * 60_000;

/// What could not be spooled yet (already scrubbed), oldest first.
#[derive(Default)]
struct Held {
    /// Numbers what Kora keeps a state by ([`crate::order`]).
    order: Option<Order>,
    items: VecDeque<(Kind, Severity, serde_json::Value)>,
    /// Items that did not fit.
    lost: u64,
    /// A waiting item was over the spool's cap once it got there.
    evicted: bool,
}

impl Held {
    /// Spool an item, or keep it behind the ones already waiting (FT-1577).
    /// False when the item is gone: over the cap, or no room to keep it.
    fn put(
        &mut self,
        spool: &Mutex<Spool>,
        kind: Kind,
        sev: Severity,
        body: serde_json::Value,
    ) -> bool {
        if self.items.is_empty() {
            match spool.lock() {
                Ok(mut s) => match s.push(kind, sev, body.clone()) {
                    Ok(seq) => return s.holds(seq),
                    Err(x) => log(&x),
                },
                Err(_) => log("spool lock"),
            }
        }
        if self.items.len() < HELD_MAX {
            self.items.push_back((kind, sev, body));
            true
        } else {
            self.lost += 1;
            false
        }
    }

    /// Spool what waits, in order, up to the first that fails.
    fn retry(&mut self, spool: &Mutex<Spool>) {
        let Ok(mut s) = spool.lock() else { return };
        while let Some((kind, sev, body)) = self.items.front() {
            let Ok(seq) = s.push(*kind, *sev, body.clone()) else {
                return;
            };
            self.evicted |= !s.holds(seq);
            self.items.pop_front();
        }
    }
}

enum Sinks {
    Live {
        spool: Arc<Mutex<Spool>>,
        warn_log: Option<Jsonl>,
        held: Held,
    },
    File(Jsonl),
}

impl Sinks {
    /// False when the item is not in the spool and will not be.
    fn put(&mut self, o: &Out) -> bool {
        match (self, o) {
            (Sinks::File(f), Out::Event(e)) => f
                .write(&Line::Event { event: e })
                .map_err(|x| log(&x))
                .is_ok(),
            (Sinks::File(f), Out::WouldHave(w)) => f
                .write(&Line::WouldHave { would_have: w })
                .map_err(|x| log(&x))
                .is_ok(),
            (Sinks::Live { spool, held, .. }, Out::Event(e)) => {
                let mut e = e.clone();
                if let Some(o) = held.order.as_mut() {
                    o.stamp(&mut e);
                }
                serde_json::to_value(&e).is_ok_and(|v| held.put(spool, Kind::Event, e.severity, v))
            }
            (
                Sinks::Live {
                    spool,
                    warn_log,
                    held,
                },
                Out::WouldHave(w),
            ) => {
                if let Some(l) = warn_log.as_mut()
                    && let Err(x) = l.write(&Line::WouldHave { would_have: w })
                {
                    log(&x);
                }
                serde_json::to_value(w)
                    .is_ok_and(|v| held.put(spool, Kind::WouldHave, plan_severity(w.urgency), v))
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

    /// How many items wait in memory because the spool cannot be written.
    /// While any do, nothing more is taken from the collectors.
    fn stuck(&self) -> usize {
        match self {
            Sinks::Live { held, .. } => held.items.len(),
            Sinks::File(_) => 0,
        }
    }

    fn retry(&mut self) {
        if let Sinks::Live { spool, held, .. } = self {
            held.retry(spool);
        }
    }

    /// The items that did not fit in memory, since last asked.
    fn take_lost(&mut self) -> u64 {
        match self {
            Sinks::Live { held, .. } => std::mem::take(&mut held.lost),
            Sinks::File(_) => 0,
        }
    }

    /// Was a waiting item thrown out by the cap, since last asked?
    fn take_evicted(&mut self) -> bool {
        match self {
            Sinks::Live { held, .. } => std::mem::take(&mut held.evicted),
            Sinks::File(_) => false,
        }
    }

    /// The spool's lock is broken (a thread panicked holding it): only a
    /// restart, which reads the file again, mends it.
    fn poisoned(&self) -> bool {
        matches!(self, Sinks::Live { spool, .. } if spool.is_poisoned())
    }

    /// Get everything so far onto the disk. False when it is not all there.
    fn sync(&mut self) -> bool {
        self.retry();
        if self.stuck() > 0 {
            return false;
        }
        match self {
            Sinks::Live { spool, .. } => match spool.lock() {
                Ok(mut s) => s.sync().map_err(|e| log(&e)).is_ok(),
                Err(_) => false,
            },
            Sinks::File(_) => true,
        }
    }
}

fn self_event(device: &str, sev: Severity, msg: String) -> Event {
    Event::new(device, Source::App, now_ms(), sev, msg).with_field("component", "tentacle")
}

/// Says, without quoting any of it, that the spool file was damaged when it
/// was read at the start (FT-1578).
fn damage_event(device: &str, sinks: &Sinks) -> Option<Event> {
    let Sinks::Live { spool, .. } = sinks else {
        return None;
    };
    let damage = spool.lock().ok()?.damage()?;
    let what = if damage.unread {
        "it could not be read to its end".to_string()
    } else {
        format!("{} lines were skipped", damage.lines)
    };
    let kept = if damage.kept {
        "a copy is kept as spool.jsonl.damaged for 30 days"
    } else {
        "no copy could be kept"
    };
    let msg = format!("the spool file was damaged: {what}; {kept}");
    Some(self_event(device, Severity::Warning, msg))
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
    state: Option<crate::state_report::StateInventory>,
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
                let sd = sd
                    .with_facts(facts.clone())
                    .with_memory(state_dir.join("systemd.failed"));
                let sd = match &state {
                    Some(st) => sd.with_state(st.clone()),
                    None => sd,
                };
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
            Box::new({
                let d = collectors::docker::Docker::new(c.docker.socket.clone());
                match &state {
                    Some(st) => d.with_inventory(st.clone()),
                    None => d,
                }
            }),
            c.docker.max_events_per_min,
        ));
    }
    if c.smart.enabled {
        v.push((
            Box::new(Polled(
                collectors::smart::Smart::new(
                    c.smart.smartctl.clone(),
                    c.smart.devices.clone(),
                    secs(c.smart.interval_s, 6 * 3600),
                )
                .with_memory(state_dir.join("smart.json")),
            )),
            c.smart.max_events_per_min,
        ));
    }
    if c.metrics.enabled {
        v.push((
            Box::new(Polled(
                collectors::metrics::Metrics::new(
                    cfg.proc_root.clone(),
                    cfg.sys_root.clone(),
                    secs(c.metrics.interval_s, 60),
                    Duration::from_secs(c.metrics.disk_sample_s),
                    c.metrics.temp_warn_c,
                )
                .with_disk_limit(c.metrics.disk_warn_pct),
            )),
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
            Box::new(Polled(
                collectors::mac_system::MacSystem::new(
                    secs(c.mac_system.interval_s, 300),
                    c.mac_system.launchd_labels.clone(),
                    c.mac_system.restart_threshold,
                    Duration::from_secs(c.mac_system.restart_window_s),
                )
                .with_memory(state_dir.join("mac_system.waiting")),
            )),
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
    restart_pause: Duration,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tentacle-push".into())
        .spawn(move || {
            // FT-1582: a panic does not end the pushing for good.
            collectors::keep_running(
                &mut ctx,
                |_| stop.load(Ordering::Relaxed),
                restart_pause,
                |ctx| push_loop(ctx, &spool, &states, &stop),
                |ctx| {
                    ctx.pusher.reset();
                    let why = "the push thread panicked and is started again";
                    log(why);
                    set_push_state(&states, false, Some(why.into()));
                    spool_event(
                        &spool,
                        &self_event(&ctx.device, Severity::Error, why.into()),
                    );
                },
            );
        })
}

fn push_loop(ctx: &mut PushCtx, spool: &Arc<Mutex<Spool>>, states: &States, stop: &AtomicBool) {
    let mut plog = push::PushLog::default();
    // items tried on their own: their success says nothing of the batches
    let mut probe_log = push::PushLog::default();
    while !stop.load(Ordering::Relaxed) {
        let mut events = Vec::new();
        // nothing left to try on its own (it left another way): what was
        // said of those items is over
        if probe_log.is_failing() && spool.lock().is_ok_and(|s| !push::has_probe_items(&s)) {
            probe_log = push::PushLog::default();
        }
        let now = now_ms();
        let step = ctx.pusher.step(spool, now, &mut events);
        for note in ctx.pusher.take_notes() {
            log(&note);
        }
        for e in &events {
            spool_event(spool, e);
        }
        match step {
            push::Step::Idle => std::thread::sleep(Duration::from_millis(500)),
            push::Step::Waiting => std::thread::sleep(Duration::from_millis(200)),
            push::Step::Delivered { orders, .. } => {
                let of = if ctx.pusher.probed() {
                    &mut probe_log
                } else {
                    &mut plog
                };
                if let Some(line) = of.delivered(now) {
                    log(&line);
                }
                set_push_state(states, true, None);
                for order in orders.iter().take(16) {
                    handle_order(ctx, order, spool);
                }
            }
            push::Step::Retry(why) | push::Step::Dropped(why) | push::Step::Parked(why) => {
                let of = if ctx.pusher.probed() {
                    &mut probe_log
                } else {
                    &mut plog
                };
                let line = if ctx.pusher.away() {
                    of.failed_away(now, &why, ctx.pusher.asked_ms())
                } else {
                    of.failed(now, &why)
                };
                if let Some(line) = line {
                    log(&line);
                }
                set_push_state(states, false, Some(why));
            }
            // Each wait is long, so each one gets its line.
            push::Step::ProbeRefused(why) => {
                probe_log.still_refused(now);
                log(&why);
            }
            push::Step::Heartbeat { orders } => {
                if let Some(line) = plog.reached(now) {
                    log(&line);
                }
                for order in orders.iter().take(16) {
                    handle_order(ctx, order, spool);
                }
            }
            push::Step::Refused(state) => {
                let why = format!("Kora does not take this device yet ({state})");
                if let Some(line) = plog.failed(now, &why) {
                    log(&line);
                }
                set_push_state(states, false, Some(format!("Kora: {state}")));
            }
        }
    }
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

/// What the device key signs to make the secret of name tags (FT-1378).
const NAME_TAG_DOMAIN: &[u8] = b"flynnos/name-tag/1";

/// Run until stopped.
pub fn run(opts: Options) -> Result<(), String> {
    // the pipeline runs on this thread and scrubs every line: it does its own
    kora_core::scrub::claim_scrub_thread();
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
    // FT-1374: what is active here, for Kora's list of what should be. Linux
    // only: a Mac has no systemd, and an app sees its container, not the host
    let state = (cfg.platform == crate::config::Platform::Linux).then(|| {
        let poll_s =
            i64::try_from(cfg.collectors.systemd.interval_s.unwrap_or(30).max(1)).unwrap_or(30);
        crate::state_report::StateInventory::new(((poll_s * 3 + 60).max(300)) * 1000)
    });
    let mut state_reporter = state.clone().map(|inv| {
        crate::state_report::StateReporter::new(
            inv,
            cfg.collectors.systemd.enabled,
            cfg.collectors.docker.enabled,
            cfg.proc_root.join("1/mounts"),
        )
    });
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
        Some(p) => {
            // the installed key when it can be read, so names get the same
            // tags as the installed Tentacle's; else one of this run's own
            let installed = cfg
                .key_file
                .clone()
                .unwrap_or_else(|| cfg.state_dir.join(crate::keys::KEY_FILE));
            let key = match DeviceKey::load_file(&installed) {
                Ok(key) => key,
                Err(_) => DeviceKey::load_or_create(&state_dir)?.0,
            };
            pipeline.set_name_key(&key.sign(NAME_TAG_DOMAIN));
            Sinks::File(Jsonl::open(p, 0)?)
        }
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
            pipeline.set_name_key(&key.sign(NAME_TAG_DOMAIN));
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
                        collectors::RESTART_PAUSE,
                    )
                    .map_err(|e| format!("push thread: {}", e.kind()))?;
                }
                None => log("no [kora] in the config: spooling only"),
            }
            Sinks::Live {
                spool,
                warn_log,
                held: Held {
                    order: Some(Order::open(&state_dir)),
                    ..Held::default()
                },
            }
        }
    };

    let (journal_cursor, kmsg_resume) = if out_mode {
        (None, None)
    } else {
        read_cursors(&state_dir)
    };
    let (tx, rx) = sync_channel::<Raw>(4096);
    let queue_full = Arc::new(AtomicU64::new(0));
    let queued = Arc::new(AtomicUsize::new(0));
    let list = build_collectors(
        &cfg,
        &state_dir,
        journal_cursor,
        kmsg_resume,
        units,
        state,
        facts,
    );
    let mut names = Vec::new();
    let mut held = Vec::new();
    let mut oslog = None;
    for (c, budget) in list {
        held.extend(c.on_stop());
        oslog = oslog.or_else(|| c.positions());
        let name = c.name();
        names.push(name);
        let mut sink = Sink::new(
            name,
            &cfg.device,
            budget,
            tx.clone(),
            Arc::clone(&stop),
            Arc::clone(&states),
            Arc::clone(&queue_full),
        );
        sink.share_queue(Arc::clone(&queued));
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
    if let Some(e) = damage_event(&cfg.device, &sinks) {
        for o in pipeline.process(e, now_ms()) {
            sinks.put(&o);
        }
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
        oslog,
        oslog_handled: 0,
        stuck_since: None,
        stuck_edge: Edge::default(),
        last_retry_ms: 0,
        queued,
        receipts: Vec::new(),
    };
    let mut pruned_ms = now_ms();
    let proc_root = cfg.proc_root.clone();
    while !stop.load(Ordering::Relaxed) {
        if sinks.stuck() > 0 {
            std::thread::sleep(Duration::from_millis(250));
        } else {
            lp.drain(&rx, &mut pipeline, &mut sinks);
        }
        lp.commit_told(&mut sinks);
        if sinks.poisoned() {
            return Err("the spool lock is broken; restarting".into());
        }
        let now = now_ms();
        for o in lp
            .watch_spool(&mut sinks, &states, now)
            .into_iter()
            .flat_map(|e| pipeline.process(e, now))
        {
            sinks.put(&o);
        }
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
                state: state_reporter.as_mut().and_then(|r| r.report(now)),
            };
            sinks.heartbeat(&hb, &hb_slot);
            notify.status(&format!(
                "{} events in, {} would-haves, spool {depth}",
                pipeline.stats.events_in, pipeline.stats.would_haves
            ));
        }
        if !out_mode && due(now, pruned_ms, 24 * 3_600_000) {
            crate::spool::prune_damaged(&state_dir.join("spool"), SystemTime::now());
            pruned_ms = now;
        }
        if !out_mode && lp.positions_waiting() && due(now, lp.last_cursor_save_ms, 5000) {
            lp.checkpoint(&state_dir, &mut sinks);
            lp.last_cursor_save_ms = now;
        }
        if !out_mode && (pipeline.take_unsaved() || due(now, lp.last_state_save_ms, 300_000)) {
            save_state(&pipeline, &state_file, &mut lp.last_state_hash);
            lp.last_state_save_ms = now;
        }
    }
    notify.stopping();
    // FT-1565: what a collector holds back is taken first. That waits for its
    // last read, so what it sent on the way out is in the queue below.
    let held: Vec<Event> = held.iter().flat_map(|take| take()).collect();
    // Take what is already queued, then close every window.
    if !lp.drain_now(&rx, &mut pipeline, &mut sinks, SHUTDOWN_DRAIN) {
        log("stop: events still queued; they are read again on the next start");
    }
    // FT-1565: a die held back for a recreate is sent now, not lost.
    for e in held {
        for o in pipeline.process(e, now_ms()) {
            sinks.put(&o);
        }
    }
    for o in pipeline.flush(now_ms()) {
        sinks.put(&o);
    }
    lp.commit_told(&mut sinks);
    if out_mode {
        let _ = std::fs::remove_dir_all(&state_dir);
    } else {
        if !lp.checkpoint(&state_dir, &mut sinks) {
            log("stop: the spool could not be written; events are read again on the next start");
        }
        save_state(&pipeline, &state_file, &mut lp.last_state_hash);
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
    /// The unified-log positions waiting to be saved, and how many of that
    /// collector's events have been taken.
    oslog: Option<collectors::oslog::Positions>,
    oslog_handled: u64,
    /// Since when the spool could not be written.
    stuck_since: Option<i64>,
    stuck_edge: Edge,
    last_retry_ms: i64,
    /// Bytes waiting in the queue from the collectors.
    queued: Arc<AtomicUsize>,
    /// Receipts of events taken, until they are on disk.
    receipts: Vec<Receipt>,
}

impl Loop {
    fn take(&mut self, raw: Raw, pipeline: &mut Pipeline, sinks: &mut Sinks) {
        let size = collectors::event_bytes(&raw.event);
        let _ = self
            .queued
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |q| {
                Some(q.saturating_sub(size))
            });
        if raw.collector == "oslog" {
            self.oslog_handled += 1;
        }
        let mut whole = true;
        for o in pipeline.process(raw.event, now_ms()) {
            let stored = sinks.put(&o);
            whole &= stored || !matches!(o, Out::Event(_));
        }
        // No event out means it repeats one already spooled (the window),
        // so it counts. One that was lost drops its receipt: not told.
        if whole && let Some(r) = raw.receipt {
            self.receipts.push(r);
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

    /// Count what was told as told, once it is on disk (FT-1393).
    fn commit_told(&mut self, sinks: &mut Sinks) {
        if self.receipts.is_empty() || !sinks.sync() {
            return;
        }
        if sinks.take_evicted() {
            // which one is not known: tell them all again
            self.receipts.clear();
        }
        for r in self.receipts.drain(..) {
            r.kept();
        }
    }

    fn positions_waiting(&self) -> bool {
        self.cursors_dirty || self.oslog.as_ref().is_some_and(|p| p.waiting())
    }

    /// Save the read positions, but only once everything taken so far is on
    /// disk: the spool first, then the cursors (FT-1577).
    fn checkpoint(&mut self, dir: &Path, sinks: &mut Sinks) -> bool {
        if !sinks.sync() {
            return false;
        }
        if self.cursors_dirty {
            self.save_cursors(dir);
        }
        if let Some(p) = &self.oslog {
            p.commit(self.oslog_handled);
        }
        true
    }

    /// Try a spool that could not be written again, and say when it began
    /// and ended. While it lasts the heartbeat names "spool" as failing, so
    /// Kora does not read an empty spool as all well.
    fn watch_spool(&mut self, sinks: &mut Sinks, states: &States, now: i64) -> Option<Event> {
        let state = |ok: bool| {
            if let Ok(mut m) = states.lock() {
                let s = CollectorState {
                    ok,
                    last_event_ms: None,
                    error: (!ok).then(|| "cannot be written".to_string()),
                };
                m.insert("spool".to_string(), s);
            }
        };
        if sinks.stuck() > 0 && due(now, self.last_retry_ms, HELD_RETRY_MS) {
            self.last_retry_ms = now;
            sinks.retry();
        }
        let waiting = sinks.stuck();
        if waiting > 0 {
            self.stuck_since.get_or_insert(now);
            state(false);
            if self.stuck_edge.bad(now, STUCK_REMIND_MS) {
                log(&format!(
                    "the spool cannot be written (is the disk full?): reading the logs is \
                     paused and {waiting} items wait in memory"
                ));
            }
            return None;
        }
        let since = self.stuck_since.take()?;
        self.stuck_edge.good();
        state(true);
        let lost = sinks.take_lost();
        Some(self_event(
            &self.device,
            Severity::Warning,
            format!(
                "the spool could not be written for {} s; reading the logs was paused \
                 ({lost} of the Tentacle's own items lost)",
                now.saturating_sub(since).max(0) / 1000
            ),
        ))
    }

    fn drain(&mut self, rx: &Receiver<Raw>, pipeline: &mut Pipeline, sinks: &mut Sinks) {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(raw) => self.take(raw, pipeline, sinks),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
        }
        let until = std::time::Instant::now() + LOOP_DRAIN;
        for _ in 0..1000 {
            if sinks.stuck() > 0 {
                break;
            }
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
            if sinks.stuck() > 0 {
                return false;
            }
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
        let mut failed = false;
        if let Some(c) = &self.journal_cursor
            && let Err(e) = write_atomic(&dir.join("journal.cursor"), c.as_bytes(), 0o600)
        {
            log(&e);
            failed = true;
        }
        if let Some((b, s)) = &self.kmsg_cursor
            && let Err(e) = write_atomic(
                &dir.join("kmsg.cursor"),
                format!("{b} {s}").as_bytes(),
                0o600,
            )
        {
            log(&e);
            failed = true;
        }
        self.cursors_dirty = failed;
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

#[cfg(test)]
mod data_loss_tests {
    use super::*;
    use crate::collectors::oslog::Positions;
    use crate::collectors::told::{Fact, Ledger};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tentacle-agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn raw(msg: &str, cursor: &str) -> Raw {
        Raw {
            collector: "journal",
            event: Event::new("DV-0", Source::Journal, now_ms(), Severity::Error, msg),
            cursor: Some(Cursor::Journal(cursor.into())),
            receipt: None,
        }
    }

    fn lp() -> Loop {
        Loop {
            device: "DV-0".into(),
            hb_every_ms: 60_000,
            hb_seq: 0,
            last_hb_ms: 0,
            last_tick_ms: 0,
            last_cursor_save_ms: 0,
            last_state_save_ms: 0,
            last_state_hash: 0,
            last_watchdog_ms: 0,
            watch: CollectorWatch::default(),
            spool_edge: Edge::default(),
            last_queue_full: 0,
            last_dropped_hard: 0,
            journal_cursor: None,
            kmsg_cursor: None,
            cursors_dirty: false,
            oslog: Some(Positions::default()),
            oslog_handled: 0,
            stuck_since: None,
            stuck_edge: Edge::default(),
            last_retry_ms: 0,
            queued: Arc::default(),
            receipts: Vec::new(),
        }
    }

    /// FT-1393: a fact counts as told only once its event is on disk.
    #[test]
    fn a_fact_is_told_only_once_its_event_is_in_the_spool() {
        let dir = tmp("told");
        let memory = dir.join("told.json");
        let spool_dir = dir.join("spool");
        let spool = Arc::new(Mutex::new(Spool::open(&spool_dir, 1 << 20).unwrap()));
        let mut sinks = Sinks::Live {
            spool: Arc::clone(&spool),
            warn_log: None,
            held: Held::default(),
        };
        let mut pipeline = Pipeline::new(Settings::new("DV-0"), now_ms()).unwrap();
        let ledger = Ledger::open(memory.clone());
        let fact = Fact {
            what: "waiting".into(),
            at_ms: 1,
        };
        let told = |key: &str| Ledger::open(memory.clone()).known(key).is_some();
        let with = |msg: &str, key: &str| {
            let mut r = raw(msg, "s=1");
            r.cursor = None;
            r.receipt = Some(ledger.tell(key, fact.clone()));
            r
        };

        // normal: not before the commit, then told
        let mut l = lp();
        l.take(with("disk gone", "a"), &mut pipeline, &mut sinks);
        assert!(!told("a"), "made, not yet synced");
        l.commit_told(&mut sinks);
        assert!(told("a"));

        // stopped in between: not told
        l.take(
            with("the case fan stopped turning", "b"),
            &mut pipeline,
            &mut sinks,
        );
        drop(l);
        assert!(!told("b"));
        assert_eq!(ledger.known("b"), None, "to be said again");

        // the spool cannot be written: told only once it can
        let file = spool_dir.join("spool.jsonl");
        spool.lock().unwrap().compact().unwrap();
        let kept = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let mut l = lp();
        l.take(
            with("the usb port stopped answering today", "c"),
            &mut pipeline,
            &mut sinks,
        );
        l.commit_told(&mut sinks);
        assert!(!told("c"));
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, kept).unwrap();
        l.commit_told(&mut sinks);
        assert!(told("c"));

        // thrown out by the cap at once: not told
        let spool = Arc::new(Mutex::new(Spool::in_memory(1)));
        let mut sinks = Sinks::Live {
            spool,
            warn_log: None,
            held: Held::default(),
        };
        let mut r = with("a small thing happened on this box just now", "d");
        r.event.severity = Severity::Info;
        l.take(r, &mut pipeline, &mut sinks);
        l.commit_told(&mut sinks);
        assert!(!told("d"));
        assert_eq!(ledger.known("d"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// FT-1577: the cursor never passes an event that is not on disk.
    #[test]
    fn a_failed_spool_push_leaves_the_cursor_where_it_was() {
        let dir = tmp("stuck");
        let spool_dir = dir.join("spool");
        let spool = Arc::new(Mutex::new(Spool::open(&spool_dir, 1 << 20).unwrap()));
        let mut sinks = Sinks::Live {
            spool: Arc::clone(&spool),
            warn_log: None,
            held: Held::default(),
        };
        let mut pipeline = Pipeline::new(Settings::new("DV-0"), now_ms()).unwrap();
        let mut lp = lp();
        let saved = || std::fs::read_to_string(dir.join("journal.cursor")).ok();

        lp.take(raw("disk gone", "s=1"), &mut pipeline, &mut sinks);
        assert!(lp.checkpoint(&dir, &mut sinks));
        assert_eq!(saved().as_deref(), Some("s=1"));

        // Nothing can be appended: a folder where the file was.
        let file = spool_dir.join("spool.jsonl");
        spool.lock().unwrap().compact().unwrap();
        let kept = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        lp.take(
            raw("the usb port stopped answering", "s=2"),
            &mut pipeline,
            &mut sinks,
        );
        assert!(sinks.stuck() > 0);
        assert!(!lp.checkpoint(&dir, &mut sinks));
        assert_eq!(saved().as_deref(), Some("s=1"));
        // nothing more is taken while it lasts, so nothing spins or is lost
        let (tx, rx) = sync_channel(4);
        tx.send(raw("a third, unrelated line from somewhere else", "s=3"))
            .unwrap();
        assert!(!lp.drain_now(&rx, &mut pipeline, &mut sinks, Duration::from_secs(1)));
        assert!(rx.try_recv().is_ok(), "still queued");
        let states: States = Arc::default();
        assert!(lp.watch_spool(&mut sinks, &states, 1_000).is_none());
        // the heartbeat's states say so, and a long one is a stall
        let spool_state = || states.lock().unwrap()["spool"].clone();
        assert!(!spool_state().ok);
        assert_eq!(spool_state().error.as_deref(), Some("cannot be written"));
        let quiet = AtomicU64::new(0);
        let mut said = Vec::new();
        for minute in 0..=11 {
            let now = 1_000 + minute * 60_000;
            said.extend(lp.self_checks(&states, &sinks, &quiet, now));
        }
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(
            said[0].message,
            "collector spool stalled: cannot be written"
        );

        // Room again.
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, kept).unwrap();
        let said = lp.watch_spool(&mut sinks, &states, 9_000).expect("said so");
        assert!(spool_state().ok);
        let mut again = Vec::new();
        for minute in 12..=15 {
            again.extend(lp.self_checks(&states, &sinks, &quiet, 1_000 + minute * 60_000));
        }
        assert_eq!(again.len(), 1, "{again:?}");
        assert_eq!(again[0].message, "collector spool running again");
        assert!(
            said.message.contains("could not be written for 8 s"),
            "{}",
            said.message
        );
        assert!(lp.checkpoint(&dir, &mut sinks));
        assert_eq!(saved().as_deref(), Some("s=2"));
        let on_disk = std::fs::read_to_string(&file).unwrap();
        assert!(on_disk.contains("stopped answering"), "{on_disk}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_cannot_be_spooled_is_held_up_to_a_limit() {
        let dir = tmp("held");
        let spool = Mutex::new(Spool::open(&dir, 1 << 20).unwrap());
        let file = dir.join("spool.jsonl");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let mut held = Held::default();
        for n in 0..HELD_MAX + 3 {
            held.put(&spool, Kind::Event, Severity::Error, n.into());
        }
        assert_eq!((held.items.len(), held.lost), (HELD_MAX, 3));
        // the oldest are the ones kept
        assert_eq!(held.items[0].2, serde_json::Value::from(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An fsync that fails (that of /dev/null does, on Linux) keeps the
    /// cursor back; the next try writes the whole file again.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_fsync_keeps_the_cursor_back() {
        let dir = tmp("fsync");
        let spool_dir = dir.join("spool");
        let spool = Arc::new(Mutex::new(Spool::open(&spool_dir, 1 << 20).unwrap()));
        let file = spool_dir.join("spool.jsonl");
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("/dev/null", &file).unwrap();
        let mut sinks = Sinks::Live {
            spool,
            warn_log: None,
            held: Held::default(),
        };
        let mut pipeline = Pipeline::new(Settings::new("DV-0"), now_ms()).unwrap();
        let mut lp = lp();
        lp.take(raw("disk gone", "s=1"), &mut pipeline, &mut sinks);
        assert!(!lp.checkpoint(&dir, &mut sinks));
        assert!(!dir.join("journal.cursor").exists());
        assert!(lp.checkpoint(&dir, &mut sinks));
        assert!(dir.join("journal.cursor").exists());
        let on_disk = std::fs::read_to_string(&file).unwrap();
        assert!(on_disk.contains("disk gone"), "{on_disk}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_spool_is_said_without_its_words() {
        let dir = tmp("damage");
        std::fs::write(dir.join("spool.jsonl"), "secret words, half a li").unwrap();
        let sinks = Sinks::Live {
            spool: Arc::new(Mutex::new(Spool::open(&dir, 1 << 20).unwrap())),
            warn_log: None,
            held: Held::default(),
        };
        let e = damage_event("DV-0", &sinks).expect("said");
        assert_eq!(
            e.message,
            "the spool file was damaged: 1 lines were skipped; a copy is kept as \
             spool.jsonl.damaged for 30 days"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Answers 200, after panicking on the first post.
    struct PanicsOnce(AtomicBool);

    impl push::Transport for PanicsOnce {
        fn post(
            &self,
            _: &str,
            _: &[u8],
            _: &[(&'static str, String)],
        ) -> Result<push::Response, String> {
            assert!(self.0.swap(true, Ordering::Relaxed), "synthetic panic");
            Ok(push::Response {
                status: 200,
                body: b"{}".to_vec(),
                retry_after_s: None,
            })
        }
    }

    /// FT-1582: a push thread that panics is started again, and says so.
    #[test]
    fn a_panicked_push_thread_is_started_again() {
        let spool = Arc::new(Mutex::new(Spool::in_memory(1 << 20)));
        spool_event(&spool, &self_event("DV-0", Severity::Info, "x".into()));
        let pusher = push::Pusher::new(
            Box::new(PanicsOnce(AtomicBool::new(false))),
            DeviceKey::from_seed([5; 32]),
            "DV-0",
            200,
            Duration::from_secs(2),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let states: States = Arc::default();
        let t = spawn_pusher(
            PushCtx {
                pusher,
                device: "DV-0".into(),
                act: Act::Disabled,
                act_socket: String::new(),
                modes: BTreeMap::new(),
                act_slots: push::ActSlots::new(1),
            },
            Arc::clone(&spool),
            Arc::clone(&states),
            Arc::clone(&stop),
            Duration::from_millis(50),
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while spool.lock().unwrap().depth() > 0 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        // the first item and the report of the panic both went
        assert_eq!(spool.lock().unwrap().depth(), 0);
    }

    /// Answers 599, which the log names, to every post.
    struct Always599;

    impl push::Transport for Always599 {
        fn post(
            &self,
            _: &str,
            _: &[u8],
            _: &[(&'static str, String)],
        ) -> Result<push::Response, String> {
            Ok(push::Response {
                status: 599,
                body: b"{}".to_vec(),
                retry_after_s: None,
            })
        }
    }

    /// FT-1886: what was said of items tried on their own is over once none
    /// is left, so that the next failure is said anew.
    #[test]
    fn the_push_loop_forgets_items_that_left_another_way() {
        let said = || {
            LOGGED
                .lock()
                .unwrap()
                .iter()
                .filter(|l| l.starts_with("push to Kora failed:") && l.contains("599"))
                .count()
        };
        let spool = Arc::new(Mutex::new(Spool::in_memory(1 << 20)));
        // in one lock, so that the loop never sees it unparked
        let parked = |spool: &Arc<Mutex<Spool>>| {
            let e = self_event("DV-0", Severity::Info, "x".into());
            let mut s = spool.lock().unwrap();
            s.push(Kind::Event, e.severity, serde_json::to_value(&e).unwrap())
                .unwrap();
            let seqs: Vec<u64> = s.peek(usize::MAX).iter().map(|i| i.seq).collect();
            s.set_parked(&seqs, true);
            seqs
        };
        let first = parked(&spool);
        let pusher = push::Pusher::new(
            Box::new(Always599),
            DeviceKey::from_seed([5; 32]),
            "DV-0",
            200,
            Duration::from_secs(2),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let t = spawn_pusher(
            PushCtx {
                pusher,
                device: "DV-0".into(),
                act: Act::Disabled,
                act_socket: String::new(),
                modes: BTreeMap::new(),
                act_slots: push::ActSlots::new(1),
            },
            Arc::clone(&spool),
            Arc::default(),
            Arc::clone(&stop),
            Duration::from_millis(50),
        )
        .unwrap();
        let wait_for = |n: usize| {
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while said() < n && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait_for(1);
        // it leaves another way, and the loop looks again
        spool.lock().unwrap().ack(&first).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        parked(&spool);
        wait_for(2);
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        assert_eq!(said(), 2);
    }
}
