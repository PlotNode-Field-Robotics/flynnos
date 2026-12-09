//! The unit's session: frames in, state and discovery out, writes confirmed by
//! reading the unit's own report back. `Engine` has no I/O of its own (it is
//! tested with fake frames and a recording sink); `run_link` moves bytes over
//! any `Read + Write`; `serve` adds TCP, reconnect with backoff and stale
//! detection.
//!
//! Threads, not async: one TCP stream and one MQTT connection need two
//! threads (the MQTT client already runs its own), a tokio runtime would be
//! a large dependency for no gain.

use crate::config::Config;
use crate::controls::{self, Plan};
use crate::discovery::{BRIDGE_STATUS, Topics, extra_messages, link_messages, main_messages};
use crate::entities::{main_state, pack_state};
use crate::frame::{Frame, FrameReader, encode};
use crate::log;
use crate::snapshot::{BlockId, Snapshot};
use serde_json::Value;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub trait Sink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool);
    /// Messages that could never be sent (shown on the "MQTT drops" sensor).
    fn dropped(&self) -> u64 {
        0
    }
}

/// A command from MQTT: the control key and the payload text.
pub type Command = (String, String);

struct Pending {
    plan: Plan,
    sent: Instant,
    deadline: Instant,
    source: &'static str,
}

pub struct Engine<S: Sink> {
    cfg: Config,
    sink: S,
    topics: Topics,
    prefix: String,
    snap: Snapshot,
    online: Option<bool>,
    extra_online: [Option<bool>; 2],
    seen_generation: u64,
    discovered_main: bool,
    discovered_extra: [bool; 2],
    last_publish: Option<Instant>,
    last_slow: Option<Instant>,
    pending: Vec<Pending>,
    last_write: String,
    last_frame: Instant,
    /// The TCP link to the unit is up (the Wi-Fi link sensor).
    link_up: bool,
}

/// How long extra-battery frames may be missing before it counts as gone.
const EXTRA_FRESH: Duration = Duration::from_secs(15);

impl<S: Sink> Engine<S> {
    pub fn new(cfg: Config, sink: S, prefix: &str, now: Instant) -> Self {
        let topics = Topics::new(&cfg.slug);
        Engine {
            cfg,
            sink,
            topics,
            prefix: prefix.to_string(),
            snap: Snapshot::new(),
            online: None,
            extra_online: [None; 2],
            seen_generation: 0,
            discovered_main: false,
            discovered_extra: [false; 2],
            last_publish: None,
            last_slow: None,
            pending: Vec::new(),
            last_write: "none yet".into(),
            last_frame: now,
            link_up: false,
        }
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snap
    }
    pub fn last_frame(&self) -> Instant {
        self.last_frame
    }
    pub fn is_online(&self) -> bool {
        self.online == Some(true)
    }
    pub fn pending_writes(&self) -> usize {
        self.pending.len()
    }
    pub fn last_write(&self) -> &str {
        &self.last_write
    }

    /// A new TCP connection is up. Old state is thrown away: nothing stale
    /// may be shown or used to range-check a write.
    pub fn connected(&mut self, now: Instant) {
        self.snap = Snapshot::new();
        self.last_frame = now;
        self.last_slow = None;
        self.last_publish = None;
        self.pending.clear();
        self.link_up = true;
        let l = self.topics.link();
        self.sink.publish(&l, "ON", true);
    }

    pub fn disconnected(&mut self) {
        let now = Instant::now();
        for p in std::mem::take(&mut self.pending) {
            if p.plan.link_drop {
                let ms = now.saturating_duration_since(p.sent).as_millis();
                log::warn(&format!(
                    "write ok control={} value={} confirmed_by=link_dropped in_ms={ms} source={}: the unit stopped talking after the power-off command",
                    p.plan.key, p.plan.shown, p.source
                ));
                self.last_write = format!(
                    "{} {}: confirmed (link dropped after {ms} ms)",
                    p.plan.key, p.plan.shown
                );
                continue;
            }
            log::warn(&format!(
                "write lost control={} value={}: the link dropped before the unit reported it",
                p.plan.key, p.plan.shown
            ));
            self.last_write = format!("{} {}: link lost, not confirmed", p.plan.key, p.plan.shown);
        }
        self.link_up = false;
        self.set_online(false);
        for n in 1..=2u8 {
            self.set_extra_online(n, false);
        }
        let l = self.topics.link();
        self.sink.publish(&l, "OFF", true);
    }

    fn set_online(&mut self, on: bool) {
        if self.online != Some(on) {
            self.online = Some(on);
            let t = self.topics.availability();
            self.sink
                .publish(&t, if on { "online" } else { "offline" }, true);
            if on {
                log::info("DELTA Pro is online");
            } else {
                log::warn("DELTA Pro is offline");
            }
        }
    }

    fn set_extra_online(&mut self, n: u8, on: bool) {
        let i = usize::from(n) - 1;
        if self.extra_online[i] != Some(on) {
            if self.extra_online[i].is_none() && !on {
                return;
            }
            self.extra_online[i] = Some(on);
            let t = self.topics.extra_availability(n);
            self.sink
                .publish(&t, if on { "online" } else { "offline" }, true);
        }
    }

    pub fn on_frame(&mut self, f: &Frame, now: Instant) {
        self.last_frame = now;
        if self.snap.ingest(f, now).is_none() {
            return;
        }
        self.check_pending(now);
        if self.online != Some(true) && self.snap.ready() {
            self.set_online(true);
            self.publish_discovery_if_needed();
            self.publish_state(now);
        }
    }

    fn check_pending(&mut self, now: Instant) {
        let snap = &self.snap;
        let (done, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| p.plan.confirmed_by(snap, p.sent));
        self.pending = rest;
        let any = !done.is_empty();
        for p in done {
            let ms = now.saturating_duration_since(p.sent).as_millis();
            log::info(&format!(
                "write ok control={} value={} old={:?} confirmed_in_ms={ms} source={}",
                p.plan.key, p.plan.shown, p.plan.old, p.source
            ));
            self.last_write = format!("{} {}: confirmed", p.plan.key, p.plan.shown);
        }
        if any {
            self.publish_state(now);
        }
    }

    fn publish_discovery_if_needed(&mut self) {
        if !self.discovered_main {
            for (t, p) in main_messages(&self.cfg, &self.prefix) {
                self.sink.publish(&t, &p, true);
            }
            self.discovered_main = true;
        }
    }

    fn publish_extras(&mut self, now: Instant) {
        for n in 1..=2u8 {
            let i = usize::from(n) - 1;
            let fresh = self.snap.extra_fresh(n, now, EXTRA_FRESH);
            let Some(pack) = self.snap.packs[usize::from(n)].clone().filter(|_| fresh) else {
                self.set_extra_online(n, false);
                continue;
            };
            if !self.discovered_extra[i] {
                let msgs = extra_messages(
                    &self.cfg,
                    &self.prefix,
                    n,
                    pack.cells.len(),
                    pack.temps.len(),
                );
                for (t, p) in msgs {
                    self.sink.publish(&t, &p, true);
                }
                self.discovered_extra[i] = true;
            }
            self.set_extra_online(n, true);
            let body = Value::Object(pack_state(&pack)).to_string();
            let t = self.topics.extra_state(n);
            self.sink.publish(&t, &body, false);
        }
    }

    pub fn publish_state(&mut self, now: Instant) {
        if self.online != Some(true) {
            return;
        }
        let mut m = main_state(&self.snap);
        m.insert("last_write".into(), Value::String(self.last_write.clone()));
        m.insert("mqtt_drops".into(), Value::from(self.sink.dropped()));
        let t = self.topics.state();
        self.sink.publish(&t, &Value::Object(m).to_string(), false);
        self.publish_extras(now);
        self.last_publish = Some(now);
    }

    /// Periodic work. Returns frames to send (read-only requests).
    pub fn tick(&mut self, now: Instant, generation: u64) -> Vec<Vec<u8>> {
        if generation != self.seen_generation {
            self.seen_generation = generation;
            self.discovered_main = false;
            self.discovered_extra = [false; 2];
            let t = self.topics.availability();
            if let Some(o) = self.online {
                self.sink
                    .publish(&t, if o { "online" } else { "offline" }, true);
            }
            // The Wi-Fi link sensor is announced even while the unit is
            // unreachable, so a fail-over automation can see it from the start.
            for (t, p) in link_messages(&self.cfg, &self.prefix) {
                self.sink.publish(&t, &p, true);
            }
            let l = self.topics.link();
            let up = if self.link_up { "ON" } else { "OFF" };
            self.sink.publish(&l, up, true);
            if self.online == Some(true) {
                self.publish_discovery_if_needed();
                self.publish_state(now);
            }
        }
        self.expire_pending(now);
        if self.online == Some(true)
            && self
                .last_publish
                .is_none_or(|t| now.saturating_duration_since(t) >= self.cfg.poll_interval)
        {
            self.publish_state(now);
        }
        let mut out = Vec::new();
        if self.online == Some(true)
            && self
                .last_slow
                .is_none_or(|t| now.saturating_duration_since(t) >= self.cfg.slow_interval)
        {
            self.last_slow = Some(now);
            // The only request this program sends on its own: the DC input
            // current limit (a plain read; the unit also pushes it). Never send
            // vwt12eh8's `get_dc_in_type` (5/32/82 with data 00): on a DELTA
            // Pro it is byte for byte `set_dc_in_type(0)`, a write.
            out.push(encode(5, 32, 72, &[]));
        }
        out
    }

    fn expire_pending(&mut self, now: Instant) {
        let (late, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| now >= p.deadline);
        self.pending = rest;
        let any = !late.is_empty();
        for p in late {
            if p.plan.link_drop {
                // Power off: no frame in the second half of the window means
                // the unit went silent (it is off); frames still arriving mean
                // it ignored the command.
                let half = p.sent + (p.deadline.saturating_duration_since(p.sent) / 2);
                if self.last_frame < half {
                    log::warn(&format!(
                        "write ok control={} value={} confirmed_by=frames_stopped last_frame_ms_after_send={} source={}",
                        p.plan.key,
                        p.plan.shown,
                        self.last_frame
                            .saturating_duration_since(p.sent)
                            .as_millis(),
                        p.source
                    ));
                    self.last_write = format!(
                        "{} {}: confirmed (the unit went silent)",
                        p.plan.key, p.plan.shown
                    );
                } else {
                    log::warn(&format!(
                        "write MISMATCH control={} value={}: the unit is still reporting {} s after the power-off command source={}",
                        p.plan.key,
                        p.plan.shown,
                        now.saturating_duration_since(p.sent).as_secs(),
                        p.source
                    ));
                    self.last_write = format!(
                        "{} {}: NOT confirmed, the unit is still on",
                        p.plan.key, p.plan.shown
                    );
                }
                continue;
            }
            let actual: Vec<_> = p
                .plan
                .expect
                .iter()
                .map(|e| format!("{}={:?}", e.key, self.snap.int(e.key)))
                .collect();
            log::warn(&format!(
                "write MISMATCH control={} value={} old={:?} unit_reports=[{}] source={}",
                p.plan.key,
                p.plan.shown,
                p.plan.old,
                actual.join(" "),
                p.source
            ));
            self.last_write = format!("{} {}: NOT confirmed by the unit", p.plan.key, p.plan.shown);
        }
        if any {
            self.publish_state(now);
        }
    }

    /// A control command. Returns the frame to send, or None when refused.
    pub fn command(
        &mut self,
        key: &str,
        payload: &str,
        now: Instant,
        source: &'static str,
    ) -> Option<Vec<u8>> {
        let refuse = |s: &mut Self, why: &str| {
            log::warn(&format!(
                "write refused control={key} value={payload:?} source={source}: {why}"
            ));
            s.last_write = format!("{key} {payload}: refused, {why}");
            None
        };
        if !self.cfg.allow_writes {
            return refuse(self, "writes are off (allow_writes)");
        }
        if self.online != Some(true) {
            return refuse(self, "the unit is not connected");
        }
        // One write at a time: the next frame is built from the unit's state,
        // which must first show the previous write (or its timeout).
        if let Some(p) = self.pending.first() {
            let why = format!(
                "{} {} is still waiting for the unit",
                p.plan.key, p.plan.shown
            );
            return refuse(self, &why);
        }
        match controls::plan(key, payload, &self.snap) {
            Err(e) => refuse(self, &e),
            Ok(plan) => {
                if plan.link_drop {
                    log::warn(&format!(
                        "write sent control={} value={} source={source}: POWER OFF sent, everything on the outputs loses power",
                        plan.key, plan.shown
                    ));
                } else {
                    log::info(&format!(
                        "write sent control={} value={} old={:?} source={source}",
                        plan.key, plan.shown, plan.old
                    ));
                }
                let frame = plan.frame.clone();
                self.pending.push(Pending {
                    plan,
                    sent: now,
                    deadline: now + self.cfg.write_timeout,
                    source,
                });
                Some(frame)
            }
        }
    }

    pub fn age(&self, b: BlockId, now: Instant) -> Option<Duration> {
        self.snap.age(b, now)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkEnd {
    Closed,
    Io(String),
    Stale,
    Stop,
}

/// Move bytes until the link ends.
pub fn run_link<S: Read + Write, K: Sink>(
    engine: &mut Engine<K>,
    stream: &mut S,
    cmds: &Receiver<Command>,
    generation: &AtomicU64,
    stop: &AtomicBool,
    stale: Duration,
) -> LinkEnd {
    // Commands that piled up while the link was down are old: drop them.
    let mut dropped = 0;
    while cmds.try_recv().is_ok() {
        dropped += 1;
    }
    if dropped > 0 {
        log::warn(&format!(
            "dropped {dropped} command(s) queued while the unit was away"
        ));
    }
    let mut reader = FrameReader::new();
    let mut buf = [0u8; 4096];
    loop {
        if stop.load(Ordering::Relaxed) {
            return LinkEnd::Stop;
        }
        match stream.read(&mut buf) {
            Ok(0) => return LinkEnd::Closed,
            Ok(n) => {
                reader.push(&buf[..n]);
                let now = Instant::now();
                while let Some(f) = reader.next_frame() {
                    engine.on_frame(&f, now);
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e) => return LinkEnd::Io(e.kind().to_string()),
        }
        let now = Instant::now();
        while let Ok((key, payload)) = cmds.try_recv() {
            if let Some(frame) = engine.command(&key, &payload, now, "mqtt")
                && let Err(e) = stream.write_all(&frame)
            {
                return LinkEnd::Io(e.kind().to_string());
            }
        }
        for frame in engine.tick(now, generation.load(Ordering::SeqCst)) {
            if let Err(e) = stream.write_all(&frame) {
                return LinkEnd::Io(e.kind().to_string());
            }
        }
        if now.saturating_duration_since(engine.last_frame()) > stale {
            return LinkEnd::Stale;
        }
    }
}

pub fn open(host: &str, port: u16) -> Result<TcpStream, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve the unit's address: {}", e.kind()))?
        .next()
        .ok_or("the unit's address has no IP")?;
    let s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| format!("cannot connect: {}", e.kind()))?;
    s.set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

/// Connect, run, reconnect with backoff (2 s doubling to 60 s) until `stop`.
pub fn serve<K: Sink>(
    mut engine: Engine<K>,
    cfg: &Config,
    cmds: &Receiver<Command>,
    generation: &AtomicU64,
    stop: &AtomicBool,
) {
    let mut backoff = Duration::from_secs(2);
    let mut failing = false;
    while !stop.load(Ordering::Relaxed) {
        match open(&cfg.host, cfg.port) {
            Ok(mut stream) => {
                log::info("connected to the unit");
                failing = false;
                let t0 = Instant::now();
                engine.connected(t0);
                let end = run_link(
                    &mut engine,
                    &mut stream,
                    cmds,
                    generation,
                    stop,
                    cfg.stale_timeout,
                );
                engine.disconnected();
                log::warn(&format!("link ended: {end:?}; reconnecting"));
                if end == LinkEnd::Stop {
                    return;
                }
                if t0.elapsed() > Duration::from_secs(30) {
                    backoff = Duration::from_secs(2);
                }
            }
            Err(e) => {
                if !failing {
                    log::warn(&format!("{e}; will keep trying"));
                    failing = true;
                }
                // Tell Home Assistant straight away (and again on every try is
                // not needed: set_online only publishes on a change).
                engine.disconnected();
            }
        }
        let until = Instant::now() + backoff;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// The add-on-wide status topic, re-exported for the MQTT glue.
pub const STATUS_TOPIC: &str = BRIDGE_STATUS;

pub mod testing {
    use super::Sink;

    /// Records every publish.
    #[derive(Default)]
    pub struct Recorder {
        pub msgs: Vec<(String, String, bool)>,
    }

    impl Sink for Recorder {
        fn publish(&mut self, topic: &str, payload: &str, retain: bool) {
            self.msgs
                .push((topic.to_string(), payload.to_string(), retain));
        }
    }

    impl Recorder {
        pub fn last(&self, topic: &str) -> Option<&str> {
            self.msgs
                .iter()
                .rev()
                .find(|(t, _, _)| t == topic)
                .map(|(_, p, _)| p.as_str())
        }
        pub fn count(&self, topic: &str) -> usize {
            self.msgs.iter().filter(|(t, _, _)| t == topic).count()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Recorder;
    use super::*;
    use crate::snapshot::testutil::{fixture, fixtures};

    fn cfg(writes: bool) -> Config {
        Config::parse(&format!(
            r#"{{"host": "unit.example", "allow_writes": {writes}, "write_timeout_s": 5}}"#
        ))
        .unwrap()
    }

    fn engine(writes: bool) -> (Engine<Recorder>, Instant) {
        let t = Instant::now();
        let mut e = Engine::new(cfg(writes), Recorder::default(), "homeassistant", t);
        e.connected(t);
        (e, t)
    }

    fn feed_all(e: &mut Engine<Recorder>, t: Instant) {
        for (_, f) in fixtures() {
            e.on_frame(&f, t);
        }
    }

    const AVAIL: &str = "ecoflow_reader/ecoflow_delta_pro/availability";
    const STATE: &str = "ecoflow_reader/ecoflow_delta_pro/state";
    const LINK: &str = "ecoflow_reader/ecoflow_delta_pro/link";

    #[test]
    fn goes_online_only_when_the_four_blocks_are_in() {
        let (mut e, t) = engine(false);
        e.on_frame(&fixture("product_info_pd"), t);
        e.on_frame(&fixture("pd"), t);
        e.on_frame(&fixture("ems"), t);
        e.on_frame(&fixture("inv"), t);
        assert!(!e.is_online());
        e.on_frame(&fixture("mppt"), t);
        assert!(e.is_online());
        assert_eq!(e.sink().last(AVAIL), Some("online"));
        assert_eq!(e.sink().last(LINK), Some("ON"));
        let st: Value = serde_json::from_str(e.sink().last(STATE).unwrap()).unwrap();
        assert_eq!(st["ac_out"], true);
        assert_eq!(st["ac_frequency"], "60 Hz");
        assert_eq!(st["charge_limit"], 100);
        assert_eq!(st["beeper"], true);
        assert!(
            e.sink()
                .msgs
                .iter()
                .any(|(t, _, r)| t.ends_with("/ac_out/config") && *r)
        );
    }

    #[test]
    fn extra_battery_gets_its_own_device_and_state() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        e.tick(t, 1);
        let ex = "ecoflow_reader/ecoflow_delta_pro/extra1/state";
        assert!(e.sink().last(ex).is_some());
        assert_eq!(
            e.sink()
                .last("ecoflow_reader/ecoflow_delta_pro/extra1/availability"),
            Some("online")
        );
        assert!(
            e.sink()
                .msgs
                .iter()
                .any(|(t, _, _)| t.contains("ecoflow_ecoflow_delta_pro_extra1/cell_15_voltage"))
        );
        assert!(
            e.sink()
                .last("ecoflow_reader/ecoflow_delta_pro/extra2/availability")
                .is_none()
        );
    }

    #[test]
    fn extra_pack_from_the_fixtures_publishes_state_and_all_its_discovery() {
        // The extra pack (src 6, num 1) is in the fixtures: it must produce
        // state, go online and announce every entity (so a missing extra
        // battery in Home Assistant is not a problem of the engine).
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        e.tick(t, 1);
        let st = e
            .sink()
            .last("ecoflow_reader/ecoflow_delta_pro/extra1/state")
            .expect("extra1 state");
        let v: Value = serde_json::from_str(st).unwrap();
        assert!(v.as_object().unwrap().len() > 10);
        let n = e
            .sink()
            .msgs
            .iter()
            .filter(|(t, _, r)| *r && t.contains("ecoflow_ecoflow_delta_pro_extra1/"))
            .count();
        assert!(n > 40, "only {n} extra1 discovery configs");
    }

    #[test]
    fn the_drop_counter_is_in_the_state() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        e.tick(t, 1);
        let st: Value = serde_json::from_str(e.sink().last(STATE).unwrap()).unwrap();
        assert_eq!(st["mqtt_drops"], 0);
    }

    #[test]
    fn disconnect_marks_everything_offline() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        e.tick(t, 1);
        e.disconnected();
        assert_eq!(e.sink().last(AVAIL), Some("offline"));
        assert_eq!(e.sink().last(LINK), Some("OFF"));
        assert_eq!(
            e.sink()
                .last("ecoflow_reader/ecoflow_delta_pro/extra1/availability"),
            Some("offline")
        );
    }

    #[test]
    fn state_is_published_at_the_poll_interval() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        e.tick(t, 1);
        let n = e.sink().count(STATE);
        e.tick(t + Duration::from_secs(2), 1);
        assert_eq!(e.sink().count(STATE), n);
        e.tick(t + Duration::from_secs(6), 1);
        assert_eq!(e.sink().count(STATE), n + 1);
    }

    #[test]
    fn discovery_is_repeated_when_the_generation_changes() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        let n = e
            .sink()
            .msgs
            .iter()
            .filter(|(t, _, _)| t.ends_with("/ac_out/config"))
            .count();
        e.tick(t, 1);
        e.tick(t, 1);
        let m = e
            .sink()
            .msgs
            .iter()
            .filter(|(t, _, _)| t.ends_with("/ac_out/config"))
            .count();
        assert_eq!(
            m,
            2 * n,
            "once for the generation change (the first online counted)"
        );
    }

    #[test]
    fn only_the_dc_input_current_get_is_sent_on_its_own() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        let out = e.tick(t, 1);
        assert_eq!(out, vec![encode(5, 32, 72, &[])]);
        assert!(e.tick(t + Duration::from_secs(1), 1).is_empty());
        assert_eq!(e.tick(t + Duration::from_secs(301), 1).len(), 1);
    }

    #[test]
    fn writes_are_refused_when_off() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        assert!(e.command("ac_out", "OFF", t, "test").is_none());
        assert!(e.last_write().contains("writes are off"));
    }

    #[test]
    fn writes_are_refused_when_offline_or_bad() {
        let (mut e, t) = engine(true);
        assert!(e.command("ac_out", "OFF", t, "test").is_none());
        feed_all(&mut e, t);
        assert!(e.command("charge_limit", "5", t, "test").is_none());
        assert!(e.last_write().contains("outside"));
        assert!(e.command("nonsense", "1", t, "test").is_none());
        assert_eq!(e.pending_writes(), 0);
    }

    /// The inverter frame with a changed byte and a good CRC.
    fn with_inv_byte(off: usize, val: u8) -> Frame {
        let mut f = fixture("inv");
        f.payload[off] = val;
        f
    }

    #[test]
    fn a_write_is_confirmed_by_the_next_report() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let t1 = t + Duration::from_secs(1);
        let frame = e.command("ac_out", "OFF", t1, "test").expect("sent");
        assert_eq!(frame, encode(4, 32, 66, &[0, 255, 255, 255, 255, 255, 255]));
        assert_eq!(e.pending_writes(), 1);
        // a report that still shows the old value does not confirm it
        e.on_frame(&with_inv_byte(45, 1), t1 + Duration::from_millis(500));
        assert_eq!(e.pending_writes(), 1);
        // offset 45 is cfg_ac_enabled
        e.on_frame(&with_inv_byte(45, 0), t1 + Duration::from_secs(1));
        assert_eq!(e.pending_writes(), 0);
        assert_eq!(e.last_write(), "ac_out OFF: confirmed");
        let st: Value = serde_json::from_str(e.sink().last(STATE).unwrap()).unwrap();
        assert_eq!(st["ac_out"], false);
        assert_eq!(st["last_write"], "ac_out OFF: confirmed");
    }

    #[test]
    fn an_unconfirmed_write_is_reported_as_a_mismatch() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let t1 = t + Duration::from_secs(1);
        e.command("ac_out", "OFF", t1, "test").unwrap();
        e.on_frame(&with_inv_byte(45, 1), t1 + Duration::from_secs(1));
        e.tick(t1 + Duration::from_secs(6), 1);
        assert_eq!(e.pending_writes(), 0);
        assert!(e.last_write().contains("NOT confirmed"));
    }

    #[test]
    fn a_write_lost_to_a_dropped_link_is_not_called_confirmed() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.command("ac_out", "OFF", t, "test").unwrap();
        e.disconnected();
        assert!(e.last_write().contains("link lost"));
        assert_eq!(e.pending_writes(), 0);
    }

    #[test]
    fn one_write_at_a_time() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let t1 = t + Duration::from_secs(1);
        assert!(e.command("ac_always_on", "OFF", t1, "test").is_some());
        // built from the old state it would undo the first write: refused
        assert!(e.command("ac_always_on_level", "30", t1, "test").is_none());
        assert!(e.last_write().contains("still waiting"));
        assert_eq!(e.pending_writes(), 1);
        // after the timeout the next write may go
        e.tick(t1 + Duration::from_secs(6), 1);
        assert!(
            e.command(
                "ac_always_on_level",
                "30",
                t1 + Duration::from_secs(6),
                "test"
            )
            .is_some()
        );
    }

    #[test]
    fn power_off_is_refused_without_allow_writes() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        assert!(e.command("power_off", "PRESS", t, "test").is_none());
        assert!(e.last_write().contains("writes are off"));
        assert_eq!(e.pending_writes(), 0);
    }

    #[test]
    fn power_off_is_confirmed_by_the_link_dropping() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let t1 = t + Duration::from_secs(1);
        let f = e.command("power_off", "PRESS", t1, "test").expect("sent");
        assert_eq!(f, encode(2, 32, 41, &[0, 0]));
        // fresh pushes do not confirm (or deny) it on their own
        feed_all(&mut e, t1 + Duration::from_millis(200));
        assert_eq!(e.pending_writes(), 1);
        assert!(
            e.command("ac_out", "OFF", t1, "test").is_none(),
            "nothing else meanwhile"
        );
        e.disconnected();
        assert!(
            e.last_write().starts_with("power_off PRESS: confirmed"),
            "{}",
            e.last_write()
        );
        assert_eq!(e.pending_writes(), 0);
    }

    #[test]
    fn power_off_is_confirmed_by_silence_or_a_mismatch_if_still_talking() {
        // silent: the last frame came right after the send
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.command("power_off", "PRESS", t, "test").unwrap();
        e.tick(t + Duration::from_secs(5), 1);
        assert!(e.last_write().contains("went silent"), "{}", e.last_write());
        // still talking at the end of the window
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.command("power_off", "PRESS", t, "test").unwrap();
        feed_all(&mut e, t + Duration::from_secs(4));
        e.tick(t + Duration::from_secs(5), 1);
        assert!(
            e.last_write().contains("NOT confirmed"),
            "{}",
            e.last_write()
        );
    }

    #[test]
    fn the_wifi_link_sensor_is_announced_while_the_unit_is_away() {
        let t = Instant::now();
        let mut e = Engine::new(cfg(false), Recorder::default(), "homeassistant", t);
        e.disconnected();
        e.tick(t, 1);
        let cfg_topic = "homeassistant/binary_sensor/ecoflow_ecoflow_delta_pro/wifi_link/config";
        assert!(e.sink().last(cfg_topic).is_some_and(|p| !p.is_empty()));
        assert_eq!(e.sink().last(LINK), Some("OFF"));
        assert!(
            !e.sink()
                .msgs
                .iter()
                .any(|(t, _, _)| t.ends_with("/ac_out/config"))
        );
    }

    #[test]
    fn reconnect_forgets_the_old_state() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.disconnected();
        e.connected(t);
        assert!(!e.snapshot().ready());
        assert!(e.command("ac_out", "OFF", t, "test").is_none());
    }
}
