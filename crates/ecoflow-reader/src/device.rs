//! The unit's session: frames in, state and discovery out, writes confirmed by
//! reading the unit's own report back. `Engine` has no I/O of its own (it is
//! tested with fake frames and a recording sink); `run_link` moves bytes over
//! any `Read + Write`; `serve` adds TCP, reconnect with backoff and stale
//! detection.
//!
//! Threads, not async: one TCP stream and one MQTT connection need two
//! threads (the MQTT client already runs its own), a tokio runtime would be
//! a large dependency for no gain.

use crate::clock::{self, boot_time};
use crate::config::Config;
use crate::controls::{self, Plan};
use crate::discovery::{BRIDGE_STATUS, Topics, extra_messages, link_messages, main_messages};
use crate::entities::{main_state, pack_state};
use crate::frame::{Frame, FrameReader, encode};
use crate::log;
use crate::snapshot::{BLOCK_FRESH, BlockId, Snapshot};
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

/// Commands are taken off the queue about every 250 ms; one that waited longer
/// than this was held up, and is refused, not run late.
pub const MAX_COMMAND_AGE: Duration = Duration::from_secs(5);

/// A command from MQTT.
#[derive(Clone, Debug)]
pub struct Command {
    /// The control key.
    pub key: String,
    pub payload: String,
    /// When it arrived.
    pub received: Instant,
    /// The same moment on the clock that counts suspend (see [`clock`]).
    pub boot: Option<Duration>,
    /// Why it must never run (retained, redelivered and so on). It is still
    /// handed to the engine, so that the refusal is logged and shown.
    pub refused: Option<&'static str>,
}

impl Command {
    /// A command that has just arrived.
    pub fn new(key: &str, payload: &str) -> Command {
        Command {
            key: key.into(),
            payload: payload.into(),
            received: Instant::now(),
            boot: boot_time(),
            refused: None,
        }
    }
}

struct Pending {
    plan: Plan,
    sent: Instant,
    /// The whole frame went into the socket.
    written: bool,
    deadline: Instant,
    source: &'static str,
}

/// A power off that is not settled. Only the unit's full state read again on a
/// new connection settles it, and only one way: it is on. Nothing ever settles
/// it as off.
struct Unsettled {
    key: &'static str,
    shown: String,
    sent: Instant,
    source: &'static str,
    /// Only state read from here on shows that the unit is on.
    since: Instant,
    /// The link came up again after the command.
    reconnected: bool,
    /// Shown as on, on the link the command went out on. A unit that shuts
    /// down slowly still reports for a while, so the end of that link makes
    /// the outcome unknown again.
    on: bool,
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
    /// Kept across reconnects, unlike `pending`. In memory only: nothing is
    /// ever sent again because of it.
    unsettled: Option<Unsettled>,
    last_write: String,
    last_frame: Instant,
    /// The TCP link to the unit is up (the Wi-Fi link sensor).
    link_up: bool,
}

/// How long extra-battery frames may be missing before it counts as gone.
const EXTRA_FRESH: Duration = BLOCK_FRESH;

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
            unsettled: None,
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
        if let Some(u) = &mut self.unsettled {
            u.since = now;
            u.reconnected = true;
        }
        self.link_up = true;
        let l = self.topics.link();
        self.sink.publish(&l, "ON", true);
    }

    /// The frame `command` returned was written to the socket in full: it is in
    /// the kernel's buffer, which is not to say the unit has it. The write stays
    /// pending until the unit's report confirms it. Until this is called it
    /// counts as not sent.
    pub fn written(&mut self) {
        let Some(p) = self.pending.last_mut() else {
            return;
        };
        p.written = true;
        if p.plan.link_drop {
            log::warn(&format!(
                "write sent control={} value={} source={}: POWER OFF sent, not yet confirmed; if the unit gets it, everything on the outputs loses power",
                p.plan.key, p.plan.shown, p.source
            ));
        } else {
            log::info(&format!(
                "write sent control={} value={} old={:?} source={}",
                p.plan.key, p.plan.shown, p.plan.old, p.source
            ));
        }
    }

    /// The link is gone, and `end` says how. A write still waiting is not
    /// confirmed by that, however it ended. That includes a power off after
    /// which the unit closed the link: it may have closed it for another
    /// reason, before or after it got the frame. Its outcome stays unknown
    /// until the unit reports again (`settle_power_off`).
    pub fn disconnected(&mut self, end: &LinkEnd) {
        if let Some(u) = self.unsettled.as_mut().filter(|u| u.on) {
            u.on = false;
            log::warn(&format!(
                "write unknown control={} value={} link_end={end:?} source={}: the unit still reported after the power-off command, then the link was lost; not confirmed, check the unit",
                u.key, u.shown, u.source
            ));
            self.last_write = format!(
                "{} {}: unknown, the unit still reported after it, then the link was lost, not confirmed",
                u.key, u.shown
            );
        }
        for p in std::mem::take(&mut self.pending) {
            let (key, shown) = (p.plan.key, &p.plan.shown);
            let sent = if p.written {
                "sent"
            } else {
                "the send failed, the unit may never have got it"
            };
            log::warn(&format!(
                "write unknown control={key} value={shown} link_end={end:?} source={}: not confirmed ({sent})",
                p.source
            ));
            self.last_write = format!("{key} {shown}: unknown, link lost, not confirmed ({sent})");
            if p.plan.link_drop {
                self.power_off_unknown(&p, Instant::now());
            }
        }
        self.link_up = false;
        self.set_online(false);
        for n in 1..=2u8 {
            self.set_extra_online(n, false);
        }
        let l = self.topics.link();
        self.sink.publish(&l, "OFF", true);
    }

    /// Remember a power off whose outcome is not known.
    fn power_off_unknown(&mut self, p: &Pending, now: Instant) {
        log::warn(
            "power off: it is not known whether the unit is off, and no contact with it does not prove that it is; check the unit",
        );
        self.keep_unsettled(p, now, false);
    }

    fn keep_unsettled(&mut self, p: &Pending, now: Instant, on: bool) {
        self.unsettled = Some(Unsettled {
            key: p.plan.key,
            shown: p.plan.shown.clone(),
            sent: p.sent,
            source: p.source,
            since: now,
            reconnected: false,
            on,
        });
    }

    /// Once the unit's full state (all four blocks) was read again it is on: a
    /// power off of unknown outcome did not switch it off, or somebody switched
    /// it on again since. The two cannot be told apart from here. Returns true
    /// when "Last write" changed.
    fn settle_power_off(&mut self, now: Instant) -> bool {
        let snap = &self.snap;
        let Some(u) = self.unsettled.as_mut().filter(|u| {
            !u.on
                && snap.ready()
                && [BlockId::Pd, BlockId::Ems, BlockId::Inv, BlockId::Mppt]
                    .into_iter()
                    .all(|b| snap.fresh_since(b, u.since))
        }) else {
            return false;
        };
        u.on = true;
        log::warn(&format!(
            "write MISMATCH control={} value={}: the unit is on, it reports {} s after the power-off command (it did not switch off, or was switched on again) source={}",
            u.key,
            u.shown,
            now.saturating_duration_since(u.sent).as_secs(),
            u.source
        ));
        self.last_write = format!(
            "{} {}: NOT confirmed, the unit is on (it did not switch off, or was switched on again)",
            u.key, u.shown
        );
        if u.reconnected {
            self.unsettled = None;
        }
        true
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
        // Before the state goes out, so that it carries the outcome, and before
        // `check_pending`, whose write is the newer one.
        let settled = self.settle_power_off(now);
        self.check_pending(now);
        if settled {
            // Does nothing before the unit is online; that publishes it below.
            self.publish_state(now);
        }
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
        // The unit carried out a newer command: "Last write" is about that now.
        if any && self.unsettled.as_ref().is_some_and(|u| u.on) {
            self.unsettled = None;
        }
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
        // Only what is shown is filtered; writes are still checked against
        // `self.snap`.
        let mut m = main_state(&self.snap.fresh_view(now, BLOCK_FRESH));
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
            // The extra batteries' too, as they are now: one whose frames
            // stopped since the last publish is offline.
            for n in 1..=2u8 {
                let i = usize::from(n) - 1;
                let Some(was) = self.extra_online[i] else {
                    continue;
                };
                let on = was && self.snap.extra_fresh(n, now, EXTRA_FRESH);
                self.extra_online[i] = Some(on);
                let t = self.topics.extra_availability(n);
                self.sink
                    .publish(&t, if on { "online" } else { "offline" }, true);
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
                // the unit went silent. It may be off, or only out of reach,
                // so that confirms nothing. Frames still arriving mean it
                // ignored the command.
                let half = p.sent + (p.deadline.saturating_duration_since(p.sent) / 2);
                if self.last_frame < half {
                    log::warn(&format!(
                        "write unknown control={} value={} last_frame_ms_after_send={} source={}: sent, the unit went silent, not confirmed",
                        p.plan.key,
                        p.plan.shown,
                        self.last_frame
                            .saturating_duration_since(p.sent)
                            .as_millis(),
                        p.source
                    ));
                    self.last_write = format!(
                        "{} {}: sent, the unit went silent, not confirmed",
                        p.plan.key, p.plan.shown
                    );
                    self.power_off_unknown(&p, now);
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
                    self.keep_unsettled(&p, now, true);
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

    /// Log a command that is not run, and show it on "Last write".
    fn refuse(&mut self, key: &str, payload: &str, source: &str, why: &str) {
        log::warn(&format!(
            "write refused control={key} value={payload:?} source={source}: {why}"
        ));
        self.last_write = format!("{key} {payload}: refused, {why}");
    }

    /// A command from the queue: [`Engine::command`], unless it was marked as
    /// not to run or is older than [`MAX_COMMAND_AGE`]. Returns the frame to
    /// send at once.
    pub fn handle_queued(&mut self, c: &Command, now: Instant) -> Option<Vec<u8>> {
        let mono = now.saturating_duration_since(c.received);
        let age = clock::age(mono, c.boot, boot_time());
        let why = match c.refused {
            Some(why) => why.to_string(),
            None if age == Duration::MAX => {
                "stale, its age is not known (the clock cannot be read)".into()
            }
            None if age > MAX_COMMAND_AGE => format!("stale, received {} s ago", age.as_secs()),
            None => return self.command(&c.key, &c.payload, now, "mqtt"),
        };
        self.refuse(&c.key, &c.payload, "mqtt", &why);
        None
    }

    /// Empty the queue without running anything: what arrived while there was
    /// no link to the unit must not reach it later.
    pub fn drop_queued(&mut self, cmds: &Receiver<Command>, why: &str) {
        while let Ok(c) = cmds.try_recv() {
            self.refuse(&c.key, &c.payload, "mqtt", c.refused.unwrap_or(why));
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
            s.refuse(key, payload, source, why);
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
        // Every write is range-checked and built from these four blocks; one
        // that has stopped arriving must not be taken for what is true now.
        let stale = [BlockId::Pd, BlockId::Ems, BlockId::Inv, BlockId::Mppt]
            .into_iter()
            .any(|b| self.snap.age(b, now).is_some_and(|a| a > BLOCK_FRESH));
        if stale {
            return refuse(self, "the unit's state is out of date");
        }
        match controls::plan(key, payload, &self.snap) {
            Err(e) => refuse(self, &e),
            Ok(plan) => {
                if plan.link_drop {
                    self.unsettled = None; // this press is the one that counts now
                }
                let frame = plan.frame.clone();
                self.pending.push(Pending {
                    plan,
                    sent: now,
                    written: false,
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
    run_link_on(engine, stream, cmds, generation, stop, stale, boot_time)
}

/// [`run_link`] with the boot clock chosen by the caller.
fn run_link_on<S: Read + Write, K: Sink>(
    engine: &mut Engine<K>,
    stream: &mut S,
    cmds: &Receiver<Command>,
    generation: &AtomicU64,
    stop: &AtomicBool,
    stale: Duration,
    boot: impl Fn() -> Option<Duration>,
) -> LinkEnd {
    // Commands that piled up while the link was down are old: drop them.
    engine.drop_queued(cmds, "queued while the unit was away");
    let mut reader = FrameReader::new();
    let mut buf = [0u8; 4096];
    let mut last_turn = (Instant::now(), boot());
    loop {
        if stop.load(Ordering::Relaxed) {
            return LinkEnd::Stop;
        }
        let read = stream.read(&mut buf);
        // A turn takes a fraction of a second. After a suspend or a long stall,
        // what is still queued for the unit is too old: give the link up, which
        // throws it away.
        let turn = (Instant::now(), boot());
        let gap = turn.0.saturating_duration_since(last_turn.0);
        // Without the boot clock `Instant` alone has to do here: reading must
        // go on. A command is still refused when its age is not known.
        let gap = match (last_turn.1, turn.1) {
            (Some(_), Some(_)) => clock::age(gap, last_turn.1, turn.1),
            _ => gap,
        };
        if gap > MAX_COMMAND_AGE {
            return LinkEnd::Stale;
        }
        last_turn = turn;
        match read {
            Ok(0) => return LinkEnd::Closed,
            Ok(n) => {
                reader.push(&buf[..n]);
                let now = Instant::now();
                while let Some(f) = reader.next_frame() {
                    engine.on_frame(&f, now);
                }
            }
            // Not `TimedOut`: an idle read is `WouldBlock`, while `TimedOut` is
            // the kernel giving the connection up. Read on, and the next read
            // is an end of stream, which would be logged as the unit closing it.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(e) => return LinkEnd::Io(e.kind().to_string()),
        }
        let now = Instant::now();
        while let Ok(c) = cmds.try_recv() {
            // The time is taken again for each: the send before may have
            // blocked, and the age is checked right before this one's.
            if let Some(frame) = engine.handle_queued(&c, Instant::now()) {
                if let Err(e) = stream.write_all(&frame) {
                    return LinkEnd::Io(e.kind().to_string());
                }
                engine.written();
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
    die_with_the_link(&s).map_err(|e| format!("cannot set up the socket: {}", e.kind()))?;
    Ok(s)
}

/// A command the unit has not acknowledged must not reach it late.
///
/// Linger 0: however the socket is closed (link given up, or the process
/// ending or killed) it is reset, and bytes still queued are thrown away.
/// `TCP_USER_TIMEOUT` (Linux): the kernel itself gives the connection up when
/// data stays unacknowledged, or cannot be sent, for [`MAX_COMMAND_AGE`].
///
/// What can still arrive: a frame already on the air or in a queue below TCP;
/// one the unit's own network stack has and its program has not read; one TCP
/// resends before the timeout runs out (it runs from the send, so up to about
/// twice [`MAX_COMMAND_AGE`] after the command was received); and one resent
/// by the kernel right after a suspend, before this program runs again.
fn die_with_the_link(s: &TcpStream) -> std::io::Result<()> {
    let sock = socket2::SockRef::from(s);
    sock.set_linger(Some(Duration::ZERO))?;
    #[cfg(target_os = "linux")]
    sock.set_tcp_user_timeout(Some(MAX_COMMAND_AGE))?;
    Ok(())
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
                // Reset at once: what the unit has not got is thrown away.
                drop(stream);
                // First, so that the outcome of a write still waiting is what
                // "Last write" ends up showing.
                engine.drop_queued(cmds, "the link to the unit was lost");
                engine.disconnected(&end);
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
                engine.disconnected(&LinkEnd::Io(e));
            }
        }
        let until = Instant::now() + backoff;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            // With the unit away this only answers a new broker connection
            // (offline again); it has nothing to send to the unit.
            engine.tick(Instant::now(), generation.load(Ordering::SeqCst));
            engine.drop_queued(cmds, "the unit is not connected");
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
        e.disconnected(&LinkEnd::Closed);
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
    fn a_write_is_refused_when_the_state_it_is_checked_against_is_old() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let late = t + BLOCK_FRESH + Duration::from_millis(1);
        // The link is alive, but only the inverter module is still reporting.
        e.on_frame(&fixture("inv"), late);
        for (key, value) in [("ac_out", "OFF"), ("power_off", "PRESS")] {
            assert!(e.command(key, value, late, "test").is_none(), "{key}");
            assert!(e.last_write().contains("out of date"), "{}", e.last_write());
        }
        assert_eq!(e.pending_writes(), 0);
        feed_all(&mut e, late);
        assert!(e.command("ac_out", "OFF", late, "test").is_some());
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
        e.disconnected(&LinkEnd::Closed);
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
    fn power_off_is_not_confirmed_by_the_unit_closing_the_link() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let t1 = t + Duration::from_secs(1);
        let f = e.command("power_off", "PRESS", t1, "test").expect("sent");
        e.written();
        assert_eq!(f, encode(2, 32, 41, &[0, 0]));
        // fresh pushes do not confirm (or deny) it on their own
        feed_all(&mut e, t1 + Duration::from_millis(200));
        assert_eq!(e.pending_writes(), 1);
        assert!(
            e.command("ac_out", "OFF", t1, "test").is_none(),
            "nothing else meanwhile"
        );
        e.disconnected(&LinkEnd::Closed);
        assert_eq!(e.last_write(), OFF_UNKNOWN);
        assert_eq!(e.pending_writes(), 0);
        // The unit stays away: still unknown, however long it takes.
        for s in 1..=100 {
            e.disconnected(&LinkEnd::Io("cannot connect".into()));
            e.tick(t1 + Duration::from_secs(60 * s), 1);
        }
        assert_eq!(e.last_write(), OFF_UNKNOWN);
        assert_eq!(e.sink().last(AVAIL), Some("offline"));
        assert_never_confirmed(&e);
    }

    const OFF_UNKNOWN: &str = "power_off PRESS: unknown, link lost, not confirmed (sent)";
    const OFF_BUT_ON: &str = "power_off PRESS: NOT confirmed, the unit is on (it did not switch off, or was switched on again)";

    fn assert_never_confirmed(e: &Engine<Recorder>) {
        assert!(
            !e.sink()
                .msgs
                .iter()
                .any(|(_, p, _)| p.contains("PRESS: confirmed"))
        );
    }

    #[test]
    fn a_unit_that_reports_after_a_reconnect_settles_the_power_off_as_on() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.command("power_off", "PRESS", t, "test").unwrap();
        e.written();
        e.disconnected(&LinkEnd::Closed);
        let before = e.sink().count(STATE);
        let t1 = t + Duration::from_secs(3);
        e.connected(t1);
        // A link alone, or part of the state, settles nothing.
        assert_eq!(e.last_write(), OFF_UNKNOWN);
        e.on_frame(&fixture("product_info_pd"), t1);
        e.on_frame(&fixture("pd"), t1);
        assert_eq!(e.last_write(), OFF_UNKNOWN);
        feed_all(&mut e, t1);
        assert_eq!(e.last_write(), OFF_BUT_ON);
        // The first state sent on the new link has the outcome already.
        let first = e
            .sink()
            .msgs
            .iter()
            .filter(|(topic, _, _)| topic == STATE)
            .nth(before)
            .unwrap();
        let first: Value = serde_json::from_str(&first.1).unwrap();
        assert_eq!(first["last_write"], OFF_BUT_ON);
        assert_never_confirmed(&e);
        // Nothing is sent again, and the unit can be controlled as before.
        assert_eq!(e.pending_writes(), 0);
        assert_eq!(e.tick(t1, 1), vec![encode(5, 32, 72, &[])]);
        assert!(e.command("ac_out", "OFF", t1, "test").is_some());
        e.on_frame(&with_inv_byte(45, 0), t1);
        assert_eq!(e.last_write(), "ac_out OFF: confirmed");
    }

    #[test]
    fn a_unit_that_reports_again_after_going_silent_is_on() {
        for reconnect in [false, true] {
            let (mut e, t) = engine(true);
            feed_all(&mut e, t);
            e.command("power_off", "PRESS", t, "test").unwrap();
            e.written();
            e.tick(t + Duration::from_secs(5), 1);
            assert!(e.last_write().contains("went silent"), "{}", e.last_write());
            let t1 = t + Duration::from_secs(8);
            if reconnect {
                e.disconnected(&LinkEnd::Stale);
                assert!(e.last_write().contains("went silent"), "{}", e.last_write());
                e.connected(t1);
            }
            feed_all(&mut e, t1);
            assert_eq!(e.last_write(), OFF_BUT_ON, "reconnect {reconnect}");
        }
    }

    #[test]
    fn a_unit_that_still_reports_and_then_drops_the_link_is_unknown_again() {
        // Shuts down slowly: a frame after the command, then the close, within
        // the window, after it, and after a silence.
        for (frame_s, tick_s, shown) in [
            (1, 2, None),
            (4, 5, Some("the unit is still on")),
            (8, 9, Some(OFF_BUT_ON)),
        ] {
            let (mut e, t) = engine(true);
            feed_all(&mut e, t);
            e.command("power_off", "PRESS", t, "test").unwrap();
            e.written();
            if frame_s > 5 {
                e.tick(t + Duration::from_secs(5), 1);
            }
            feed_all(&mut e, t + Duration::from_secs(frame_s));
            e.tick(t + Duration::from_secs(tick_s), 1);
            if let Some(s) = shown {
                assert!(e.last_write().contains(s), "{}", e.last_write());
            }
            e.disconnected(&LinkEnd::Closed);
            let gone = e.last_write().to_string();
            assert!(gone.contains("PRESS: unknown"), "{frame_s}: {gone}");
            assert!(!gone.contains("is on") && !gone.contains("still on"));
            // The unit stays away, then its state is read on a new link.
            e.disconnected(&LinkEnd::Io("cannot connect".into()));
            assert_eq!(e.last_write(), gone);
            let t1 = t + Duration::from_secs(20);
            e.connected(t1);
            assert_eq!(e.last_write(), gone);
            feed_all(&mut e, t1);
            assert_eq!(e.last_write(), OFF_BUT_ON);
            // That is final: a later drop says nothing about the command.
            e.disconnected(&LinkEnd::Closed);
            assert_eq!(e.last_write(), OFF_BUT_ON);
            assert_never_confirmed(&e);
        }
    }

    #[test]
    fn on_the_same_link_only_the_full_state_settles_a_power_off_and_at_once() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.command("power_off", "PRESS", t, "test").unwrap();
        e.written();
        e.tick(t + Duration::from_secs(5), 1);
        let t1 = t + Duration::from_secs(8);
        for name in ["pd", "ems", "inv"] {
            e.on_frame(&fixture(name), t1);
            assert!(e.last_write().contains("went silent"), "{}", e.last_write());
        }
        let before = e.sink().count(STATE);
        e.on_frame(&fixture("mppt"), t1);
        assert_eq!(e.last_write(), OFF_BUT_ON);
        // Sent with that frame, not at the next poll.
        assert_eq!(e.sink().count(STATE), before + 1);
        assert_eq!(state(&e)["last_write"], OFF_BUT_ON);
    }

    /// The unit is closing the link just as the press comes in: the write still
    /// goes into the socket, and the next read is the end of the stream.
    struct Closing(Option<std::sync::mpsc::Sender<Command>>);
    impl Read for Closing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            let Some(tx) = self.0.take() else {
                return Ok(0);
            };
            tx.send(Command::new("power_off", "PRESS")).unwrap();
            Err(ErrorKind::WouldBlock.into())
        }
    }
    impl Write for Closing {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_link_that_closes_before_the_unit_got_the_power_off_confirms_nothing() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let (tx, rx) = std::sync::mpsc::channel();
        let end = run_link(
            &mut e,
            &mut Closing(Some(tx)),
            &rx,
            &AtomicU64::new(0),
            &AtomicBool::new(false),
            Duration::from_secs(20),
        );
        assert_eq!(end, LinkEnd::Closed);
        assert_eq!(e.pending_writes(), 1, "the press reached the engine");
        e.disconnected(&end);
        assert_eq!(e.last_write(), OFF_UNKNOWN);
        assert_never_confirmed(&e);
    }

    #[test]
    fn power_off_then_silence_is_not_confirmed_and_a_mismatch_if_still_talking() {
        // silent: the last frame came right after the send
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.command("power_off", "PRESS", t, "test").unwrap();
        e.tick(t + Duration::from_secs(5), 1);
        assert!(e.last_write().contains("went silent"), "{}", e.last_write());
        assert!(
            e.last_write().contains("not confirmed"),
            "{}",
            e.last_write()
        );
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

    /// A quiet link that cannot send. It queues a power-off press on the first
    /// read (commands queued before the link is up are dropped).
    struct NoSend(Option<std::sync::mpsc::Sender<Command>>);
    impl Read for NoSend {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            if let Some(tx) = self.0.take() {
                tx.send(Command::new("power_off", "PRESS")).unwrap();
            }
            Err(ErrorKind::WouldBlock.into())
        }
    }
    impl Write for NoSend {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn power_off_that_could_not_be_sent_is_not_confirmed() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = NoSend(Some(tx));
        let end = run_link(
            &mut e,
            &mut s,
            &rx,
            &AtomicU64::new(0),
            &AtomicBool::new(false),
            Duration::from_secs(20),
        );
        assert!(matches!(end, LinkEnd::Io(_)), "{end:?}");
        assert_eq!(e.pending_writes(), 1, "the press reached the engine");
        e.disconnected(&end);
        assert!(
            e.last_write()
                .starts_with("power_off PRESS: unknown, link lost, not confirmed (the send failed"),
            "{}",
            e.last_write()
        );
    }

    #[test]
    fn power_off_is_not_confirmed_however_the_link_ends() {
        let ends = [
            (true, LinkEnd::Closed),
            (true, LinkEnd::Io("timed out".into())),
            (true, LinkEnd::Stale),
            (true, LinkEnd::Stop),
            (false, LinkEnd::Closed),
        ];
        for (written, end) in ends {
            let (mut e, t) = engine(true);
            feed_all(&mut e, t);
            e.command("power_off", "PRESS", t, "test").unwrap();
            if written {
                e.written();
            }
            e.disconnected(&end);
            assert!(
                e.last_write().contains("unknown, link lost, not confirmed"),
                "{written} {end:?}: {}",
                e.last_write()
            );
            assert_eq!(e.pending_writes(), 0);
        }
    }

    /// A link the kernel gave up: the read fails with "timed out" once, and
    /// the next one is an end of stream.
    struct TimedOutLink(bool);
    impl Read for TimedOutLink {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                Ok(0)
            } else {
                Err(ErrorKind::TimedOut.into())
            }
        }
    }
    impl Write for TimedOutLink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_connection_that_timed_out_is_not_read_as_the_unit_closing_it() {
        let (mut e, _) = engine(true);
        let (_tx, rx) = std::sync::mpsc::channel();
        let end = run_link(
            &mut e,
            &mut TimedOutLink(false),
            &rx,
            &AtomicU64::new(0),
            &AtomicBool::new(false),
            Duration::from_secs(20),
        );
        assert!(matches!(end, LinkEnd::Io(_)), "{end:?}");
    }

    /// A read that returns only after the loop has stood still too long.
    struct Stalled(std::sync::mpsc::Sender<Command>);
    impl Read for Stalled {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(MAX_COMMAND_AGE + Duration::from_millis(100));
            self.0.send(Command::new("ac_out", "OFF")).unwrap();
            Err(ErrorKind::WouldBlock.into())
        }
    }
    impl Write for Stalled {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            panic!("nothing may be sent after a stall");
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_stalled_loop_gives_the_link_up_before_sending_anything() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        let (tx, rx) = std::sync::mpsc::channel();
        let end = run_link(
            &mut e,
            &mut Stalled(tx),
            &rx,
            &AtomicU64::new(0),
            &AtomicBool::new(false),
            Duration::from_secs(60),
        );
        assert_eq!(end, LinkEnd::Stale);
    }

    /// Pushes the fixture frames on the first read with a command behind them,
    /// then asks the link to stop.
    #[cfg(target_os = "linux")]
    struct Pushes<'a> {
        tx: std::sync::mpsc::Sender<Command>,
        stop: &'a AtomicBool,
        written: Vec<u8>,
    }
    #[cfg(target_os = "linux")]
    impl Read for Pushes<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let bytes: Vec<u8> = include_str!("../tests/fixtures/delta_pro_frames.txt")
                .lines()
                .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
                .flat_map(|l| crate::frame::from_hex(l.split_once(' ').unwrap().1).unwrap())
                .collect();
            buf[..bytes.len()].copy_from_slice(&bytes);
            let mut c = ac_off();
            c.boot = None;
            self.tx.send(c).unwrap();
            self.stop.store(true, Ordering::Relaxed);
            Ok(bytes.len())
        }
    }
    #[cfg(target_os = "linux")]
    impl Write for Pushes<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_unreadable_clock_refuses_commands_but_not_reading() {
        let (mut e, _) = engine(true);
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = AtomicBool::new(false);
        let mut s = Pushes {
            tx,
            stop: &stop,
            written: Vec::new(),
        };
        let end = run_link_on(
            &mut e,
            &mut s,
            &rx,
            &AtomicU64::new(0),
            &stop,
            Duration::from_secs(20),
            || None,
        );
        assert_eq!(end, LinkEnd::Stop);
        assert!(e.is_online());
        let frame = encode(4, 32, 66, &[0, 255, 255, 255, 255, 255, 255]);
        assert!(
            !s.written
                .windows(frame.len())
                .any(|w| w == frame.as_slice())
        );
        assert!(
            e.last_write().contains("age is not known"),
            "{}",
            e.last_write()
        );
    }

    /// A quiet link that records what is written. On the first read it queues
    /// `arrives`, then it asks the link to stop.
    struct Quiet<'a> {
        tx: std::sync::mpsc::Sender<Command>,
        arrives: Vec<Command>,
        stop: &'a AtomicBool,
        written: Vec<u8>,
    }
    impl Read for Quiet<'_> {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            for c in self.arrives.drain(..) {
                self.tx.send(c).unwrap();
            }
            self.stop.store(true, Ordering::Relaxed);
            Err(ErrorKind::WouldBlock.into())
        }
    }
    impl Write for Quiet<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Run a ready engine's link with `queued` waiting before it starts and
    /// `arrives` coming in while it runs. Returns the control frames sent.
    fn link_sends(writes: bool, queued: Vec<Command>, arrives: Vec<Command>) -> (usize, String) {
        let (mut e, t) = engine(writes);
        feed_all(&mut e, t);
        let (tx, rx) = std::sync::mpsc::channel();
        for c in queued {
            tx.send(c).unwrap();
        }
        let stop = AtomicBool::new(false);
        let mut s = Quiet {
            tx,
            arrives,
            stop: &stop,
            written: Vec::new(),
        };
        let end = run_link(
            &mut e,
            &mut s,
            &rx,
            &AtomicU64::new(0),
            &stop,
            Duration::from_secs(20),
        );
        assert_eq!(end, LinkEnd::Stop);
        let frame = encode(4, 32, 66, &[0, 255, 255, 255, 255, 255, 255]);
        let sent = s
            .written
            .windows(frame.len())
            .filter(|w| *w == frame.as_slice())
            .count();
        (sent, e.last_write().to_string())
    }

    fn ac_off() -> Command {
        Command::new("ac_out", "OFF")
    }

    #[test]
    fn a_fresh_command_is_sent_once_and_never_with_writes_off() {
        assert_eq!(link_sends(true, vec![], vec![ac_off()]).0, 1);
        let (sent, last) = link_sends(false, vec![ac_off()], vec![ac_off()]);
        assert_eq!(sent, 0);
        assert!(last.contains("writes are off"), "{last}");
    }

    #[test]
    fn a_command_kept_across_a_reconnect_is_not_sent() {
        let (sent, last) = link_sends(true, vec![ac_off()], vec![]);
        assert_eq!(sent, 0);
        assert!(last.contains("queued while the unit was away"), "{last}");
    }

    #[test]
    fn a_command_past_the_age_limit_or_marked_refused_is_not_sent() {
        let mut old = ac_off();
        old.received = old
            .received
            .checked_sub(MAX_COMMAND_AGE + Duration::from_secs(1))
            .unwrap();
        let (sent, last) = link_sends(true, vec![], vec![old]);
        assert_eq!(sent, 0);
        assert!(last.contains("refused, stale"), "{last}");
        let mut retained = ac_off();
        retained.refused = Some("retained");
        let (sent, last) = link_sends(true, vec![], vec![retained]);
        assert_eq!(sent, 0);
        assert_eq!(last, "ac_out OFF: refused, retained");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_command_from_before_a_suspend_is_not_sent() {
        // As after an hour asleep: `Instant` says just received, the boot clock
        // does not.
        let mut old = ac_off();
        old.boot = Some(Duration::ZERO);
        if boot_time().is_some_and(|t| t <= MAX_COMMAND_AGE) {
            return; // the host started seconds ago
        }
        let (sent, last) = link_sends(true, vec![], vec![old]);
        assert_eq!(sent, 0);
        assert!(last.contains("refused, stale"), "{last}");
    }

    #[test]
    fn a_command_is_taken_and_dropped_while_the_unit_is_away() {
        // A port nothing listens on: the link never starts.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut c = cfg(true);
        c.host = "127.0.0.1".into();
        c.port = port;
        // No buffer: a send returns only once the command has been taken.
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop2 = std::sync::Arc::clone(&stop);
        let service = std::thread::spawn(move || {
            let e = Engine::new(
                c.clone(),
                Recorder::default(),
                "homeassistant",
                Instant::now(),
            );
            serve(e, &c, &rx, &AtomicU64::new(1), &stop2);
        });
        let (done_tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || done_tx.send(tx.send(ac_off()).is_ok()));
        assert_eq!(done.recv_timeout(Duration::from_secs(30)), Ok(true));
        stop.store(true, Ordering::Relaxed);
        service.join().unwrap();
    }

    fn state(e: &Engine<Recorder>) -> Value {
        serde_json::from_str(e.sink().last(STATE).unwrap()).unwrap()
    }

    #[test]
    fn a_module_that_stops_reporting_turns_unknown() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.tick(t, 1);
        assert!(!state(&e)["ac_out"].is_null());
        for s in (3..=60).step_by(3) {
            let now = t + Duration::from_secs(s);
            e.on_frame(&fixture("pd"), now);
            e.tick(now, 1);
        }
        let st = state(&e);
        assert!(st["ac_out"].is_null(), "inverter value still shown");
        assert!(st["ac_in_present"].is_null(), "derived from the inverter");
        assert!(st["dc_input_active"].is_null(), "MPPT value still shown");
        assert!(st["battery_power"].is_null(), "no pack is reporting");
        assert!(st["charging"].is_null(), "the charge limit is not known");
        assert!(st["problem"].is_null(), "no fault cannot be claimed");
        assert!(!st["input_power"].is_null(), "PD still reports");
        assert!(!st["battery_level"].is_null(), "PD has the level too");
        // What a write is checked against is unchanged.
        assert!(e.snapshot().int("inv_cfg_ac_en").is_some());
        // The module comes back: so do its values.
        let now = t + Duration::from_secs(61);
        e.on_frame(&fixture("inv"), now);
        e.publish_state(now);
        assert!(!state(&e)["ac_out"].is_null());
    }

    #[test]
    fn a_removed_extra_battery_leaves_the_bank_power_and_problem_flag() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        // The extra battery shows a fault, then it is unplugged.
        let pack = e.snap.packs[1].as_mut().unwrap();
        pack.map.insert("bms_err".into(), crate::layout::Val::I(1));
        pack.map
            .insert("calc_power".into(), crate::layout::Val::F(-500.0));
        e.publish_state(t);
        assert_eq!(state(&e)["problem"], true);
        for s in (3..=30).step_by(3) {
            let now = t + Duration::from_secs(s);
            for name in ["pd", "ems", "inv", "mppt", "bms_main"] {
                e.on_frame(&fixture(name), now);
            }
            e.tick(now, 1);
        }
        let st = state(&e);
        assert!(!st["battery_power"].is_null());
        assert_eq!(st["battery_power"], st["main_battery_power"]);
        assert_eq!(st["problem"], false);
    }

    #[test]
    fn the_wifi_link_sensor_is_announced_while_the_unit_is_away() {
        let t = Instant::now();
        let mut e = Engine::new(cfg(false), Recorder::default(), "homeassistant", t);
        e.disconnected(&LinkEnd::Closed);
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
    fn extra_availability_is_sent_again_on_a_new_generation_as_it_is_now() {
        let (mut e, t) = engine(false);
        feed_all(&mut e, t);
        e.tick(t, 1);
        let extra = "ecoflow_reader/ecoflow_delta_pro/extra1/availability";
        let before = e.sink().count(extra);
        e.tick(t, 2);
        assert_eq!(e.sink().count(extra), before + 1);
        assert_eq!(e.sink().last(extra), Some("online"));
        // the pack's frames are old by now: it is not sent as online
        e.tick(t + Duration::from_secs(600), 3);
        assert_eq!(e.sink().last(extra), Some("offline"));
    }

    #[test]
    fn reconnect_forgets_the_old_state() {
        let (mut e, t) = engine(true);
        feed_all(&mut e, t);
        e.disconnected(&LinkEnd::Closed);
        e.connected(t);
        assert!(!e.snapshot().ready());
        assert!(e.command("ac_out", "OFF", t, "test").is_none());
    }
}
