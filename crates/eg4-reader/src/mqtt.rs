//! MQTT glue on `rumqttc` (sync client, plain TCP). Everything testable lives in
//! `discovery` and `device`; this file only moves messages.
//!
//! Publishing goes through an [`Outbox`]: the poll loop never blocks and never
//! loses a message. The outbox keeps the latest payload per topic (so a slow
//! broker cannot build a backlog of stale state), and one pump thread hands the
//! messages to the client with a blocking send (back-pressure), only while the
//! broker connection is up. Anything that still cannot be sent is counted and
//! reported at WARN in a rate-limited summary, and shown on a diagnostic sensor.

use crate::config::MqttCfg;
use crate::device::Sink;
use crate::discovery::{BRIDGE_STATUS, Topics};
use crate::log;
use rumqttc::{Client, Event, LastWill, MqttOptions, Outgoing, Packet, QoS};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Request channel of the client. Sized for the whole discovery burst (about
/// 150 configs per device) plus state, so even a burst fits without waiting.
const CHANNEL_CAPACITY: usize = 4096;
/// Most distinct topics held while the broker is away or slow.
const MAX_QUEUED: usize = 4096;
/// At most one drop summary per this long.
const REPORT_EVERY: Duration = Duration::from_secs(60);

/// Where the pump sends messages (the real client, or a fake in tests).
pub trait Transport: Send + 'static {
    /// Blocks while the transport is full; `Err` means it is gone for good.
    fn send(&self, topic: &str, payload: &str, retain: bool) -> Result<(), String>;
}

impl Transport for Client {
    fn send(&self, topic: &str, payload: &str, retain: bool) -> Result<(), String> {
        let qos = if retain {
            QoS::AtLeastOnce
        } else {
            QoS::AtMostOnce
        };
        self.publish(topic, qos, retain, payload.as_bytes().to_vec())
            .map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct Inner {
    order: VecDeque<String>,
    latest: HashMap<String, (String, bool)>,
    connected: bool,
}

/// Latest-value-per-topic queue between the engine and the MQTT client.
#[derive(Default)]
pub struct Outbox {
    inner: Mutex<Inner>,
    wake: Condvar,
    dropped: AtomicU64,
}

impl Outbox {
    pub fn new() -> Arc<Outbox> {
        Arc::new(Outbox::default())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queue a message. A topic that is already queued keeps its place and
    /// takes the newer payload. Never blocks.
    pub fn push(&self, topic: &str, payload: &str, retain: bool) {
        let mut g = self.lock();
        if let Some(slot) = g.latest.get_mut(topic) {
            *slot = (payload.to_string(), retain);
        } else if g.order.len() >= MAX_QUEUED {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        } else {
            g.order.push_back(topic.to_string());
            g.latest
                .insert(topic.to_string(), (payload.to_string(), retain));
        }
        self.wake.notify_one();
    }

    pub fn set_connected(&self, up: bool) {
        self.lock().connected = up;
        self.wake.notify_all();
    }

    /// Messages that could not be sent so far.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn queued(&self) -> usize {
        self.lock().order.len()
    }

    /// Next message once the broker is connected, or None after `wait`.
    fn pop(&self, wait: Duration) -> Option<(String, String, bool)> {
        let mut g = self.lock();
        let end = Instant::now() + wait;
        loop {
            if g.connected
                && let Some(t) = g.order.pop_front()
                && let Some((p, r)) = g.latest.remove(&t)
            {
                return Some((t, p, r));
            }
            let left = end.checked_duration_since(Instant::now())?;
            g = self
                .wake
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

/// Send queued messages until `stop` is set. Runs on its own thread, so a full
/// client channel only slows this thread down.
pub fn pump<T: Transport>(outbox: &Outbox, tx: &T, stop: &std::sync::atomic::AtomicBool) {
    let mut reported = 0;
    let mut last_report = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if let Some((t, p, r)) = outbox.pop(Duration::from_millis(500))
            && let Err(e) = tx.send(&t, &p, r)
        {
            outbox.dropped.fetch_add(1, Ordering::Relaxed);
            log::debug(&format!("mqtt publish failed: {e}"));
        }
        let total = outbox.dropped();
        if total > reported && last_report.elapsed() >= REPORT_EVERY {
            log::warn(&format!(
                "mqtt: {} message(s) could not be sent since the last report ({total} in total)",
                total - reported
            ));
            reported = total;
            last_report = Instant::now();
        }
    }
}

#[derive(Clone)]
pub struct MqttSink(pub Arc<Outbox>);

impl Sink for MqttSink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) {
        self.0.push(topic, payload, retain);
    }
    fn dropped(&self) -> u64 {
        self.0.dropped()
    }
}

/// rumqttc keeps what it had already read when a connection fails and hands it
/// out after the reconnect, where a publish would be stamped as just received.
/// So after an error no command is taken until the broker has acknowledged a
/// subscription asked for since then.
#[derive(Default)]
struct ResumeGate {
    closed: bool,
    /// Ids of the subscriptions sent since the last error.
    asked: Vec<u16>,
}

impl ResumeGate {
    fn lost(&mut self) {
        self.closed = true;
        self.asked.clear();
    }

    fn see(&mut self, ev: &Event) {
        match ev {
            Event::Outgoing(Outgoing::Subscribe(id)) if self.closed => self.asked.push(*id),
            // A SubAck left over from before the error has an id not in here.
            Event::Incoming(Packet::SubAck(a)) if self.asked.contains(&a.pkid) => {
                self.closed = false;
                self.asked.clear();
            }
            _ => {}
        }
    }
}

/// A command for one device: the setting key, the payload text and when it was
/// received, so that one that waited too long is refused, not run late.
pub type Command = (String, String, Instant);

/// Wait after a connection error before the client tries again.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// The network thread: act on each event, sending commands to their device.
/// `subscribe` runs on every (re)connect.
fn listen<E: std::fmt::Display>(
    events: impl Iterator<Item = Result<Event, E>>,
    outbox: &Outbox,
    generation: &AtomicU64,
    routes: &[(Topics, Sender<Command>)],
    ha_status: &str,
    retry: Duration,
    mut subscribe: impl FnMut(),
) {
    let mut failing = false;
    let mut gate = ResumeGate::default();
    for ev in events {
        if let Ok(e) = &ev {
            gate.see(e);
        }
        match ev {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                log::info("mqtt connected");
                failing = false;
                generation.fetch_add(1, Ordering::SeqCst);
                outbox.set_connected(true);
                outbox.push(BRIDGE_STATUS, "online", true);
                subscribe();
            }
            Ok(Event::Incoming(Packet::Publish(p))) => {
                if p.payload.len() > 128 || p.retain {
                    continue;
                }
                let body = String::from_utf8_lossy(&p.payload).into_owned();
                if p.topic == ha_status {
                    if body.trim() == "online" {
                        generation.fetch_add(1, Ordering::SeqCst);
                    }
                    continue;
                }
                if gate.closed {
                    log::info("mqtt: a message read before the reconnect is dropped");
                    continue;
                }
                for (t, tx) in routes {
                    if let Some(key) = t.command_key(&p.topic) {
                        let _ = tx.send((key.to_string(), body.clone(), Instant::now()));
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                gate.lost();
                outbox.set_connected(false);
                if !failing {
                    log::warn(&format!("mqtt connection problem: {e}; retrying"));
                    failing = true;
                }
                std::thread::sleep(retry);
            }
        }
    }
}

/// Connect and start the network thread. The returned counter goes up on every
/// (re)connect and when Home Assistant announces it is online; devices re-send
/// discovery when it changes.
pub fn connect(
    cfg: &MqttCfg,
    routes: Vec<(Topics, Sender<Command>)>,
    subscribe_commands: bool,
) -> (MqttSink, Arc<AtomicU64>) {
    let mut opts = MqttOptions::new("eg4-reader", cfg.host.clone(), cfg.port);
    opts.set_keep_alive(Duration::from_secs(30));
    if let Some(u) = &cfg.username {
        opts.set_credentials(u.clone(), cfg.password.clone().unwrap_or_default());
    }
    opts.set_last_will(LastWill::new(
        BRIDGE_STATUS,
        "offline",
        QoS::AtLeastOnce,
        true,
    ));
    // Home Assistant's birth topic follows its discovery prefix.
    let ha_status = format!("{}/status", cfg.discovery_prefix);
    let (client, mut connection) = Client::new(opts, CHANNEL_CAPACITY);
    let outbox = Outbox::new();
    let pump_box = Arc::clone(&outbox);
    let pump_client = client.clone();
    std::thread::spawn(move || {
        pump(
            &pump_box,
            &pump_client,
            &std::sync::atomic::AtomicBool::new(false),
        );
    });
    let ob = Arc::clone(&outbox);
    let generation = Arc::new(AtomicU64::new(1));
    let gen2 = Arc::clone(&generation);
    let c2 = client.clone();
    std::thread::spawn(move || {
        let subscribe = || {
            if let Err(e) = c2.try_subscribe(ha_status.as_str(), QoS::AtLeastOnce) {
                log::warn(&format!("mqtt subscribe failed: {e}"));
            }
            if subscribe_commands {
                for (t, _) in &routes {
                    if let Err(e) = c2.try_subscribe(t.command_filter(), QoS::AtLeastOnce) {
                        log::warn(&format!("mqtt command subscribe failed: {e}"));
                    }
                }
            }
        };
        listen(
            connection.iter(),
            &ob,
            &gen2,
            &routes,
            &ha_status,
            RETRY_AFTER,
            subscribe,
        );
    });
    (MqttSink(outbox), generation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{SyncSender, sync_channel};

    /// A transport with a tiny request channel, like a client whose event loop
    /// is slow: `send` blocks when the channel is full.
    struct Tiny(SyncSender<(String, String, bool)>);
    impl Transport for Tiny {
        fn send(&self, t: &str, p: &str, r: bool) -> Result<(), String> {
            self.0
                .send((t.into(), p.into(), r))
                .map_err(|e| e.to_string())
        }
    }

    fn run_pump(
        ob: &Arc<Outbox>,
        cap: usize,
    ) -> (
        Arc<AtomicBool>,
        std::sync::mpsc::Receiver<(String, String, bool)>,
    ) {
        let (tx, rx) = sync_channel(cap);
        let stop = Arc::new(AtomicBool::new(false));
        let (o, s) = (Arc::clone(ob), Arc::clone(&stop));
        std::thread::spawn(move || pump(&o, &Tiny(tx), &s));
        (stop, rx)
    }

    #[test]
    fn a_burst_far_over_the_channel_size_loses_no_discovery() {
        let ob = Outbox::new();
        ob.set_connected(true);
        let (stop, rx) = run_pump(&ob, 2);
        for i in 0..300 {
            ob.push(&format!("homeassistant/sensor/x/{i}/config"), "{}", true);
        }
        // A slow consumer: the pump must wait, not drop.
        let mut got = std::collections::HashSet::new();
        while got.len() < 300 {
            let (t, _, r) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(r);
            got.insert(t);
            std::thread::sleep(Duration::from_micros(200));
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(ob.dropped(), 0);
        assert_eq!(ob.queued(), 0);
    }

    #[test]
    fn state_is_coalesced_and_the_latest_value_wins() {
        let ob = Outbox::new();
        // Not connected yet: everything waits in the queue.
        for i in 0..1000 {
            ob.push("dev/state", &format!("v{i}"), false);
            ob.push("dev/other", &format!("w{i}"), false);
        }
        assert_eq!(ob.queued(), 2);
        ob.set_connected(true);
        let (stop, rx) = run_pump(&ob, 1);
        let a = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let b = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        stop.store(true, Ordering::Relaxed);
        assert_eq!((a.0.as_str(), a.1.as_str()), ("dev/state", "v999"));
        assert_eq!((b.0.as_str(), b.1.as_str()), ("dev/other", "w999"));
        assert_eq!(ob.dropped(), 0);
    }

    #[test]
    fn nothing_is_sent_while_the_broker_is_away_and_all_after() {
        let ob = Outbox::new();
        let (stop, rx) = run_pump(&ob, 1);
        ob.push("a/config", "1", true);
        assert!(rx.recv_timeout(Duration::from_millis(700)).is_err());
        ob.set_connected(true);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap().0,
            "a/config"
        );
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn overflow_of_distinct_topics_is_counted_not_silent() {
        let ob = Outbox::new();
        for i in 0..MAX_QUEUED + 7 {
            ob.push(&format!("t/{i}"), "x", true);
        }
        assert_eq!(ob.queued(), MAX_QUEUED);
        assert_eq!(ob.dropped(), 7);
        let mut sink = MqttSink(Arc::clone(&ob));
        assert_eq!(Sink::dropped(&sink), 7);
        sink.publish("t/0", "newer", true);
        assert_eq!(ob.dropped(), 7);
    }

    #[test]
    fn nothing_is_a_command_after_an_error_until_a_new_subscription_is_acked() {
        let sent = |id| Event::Outgoing(Outgoing::Subscribe(id));
        let acked = |pkid| {
            Event::Incoming(Packet::SubAck(rumqttc::SubAck {
                pkid,
                return_codes: Vec::new(),
            }))
        };
        let mut g = ResumeGate::default();
        assert!(!g.closed, "open on the first connection");
        g.lost();
        // left over from the old connection
        g.see(&acked(1));
        assert!(g.closed);
        g.see(&sent(2));
        g.see(&acked(1));
        assert!(g.closed);
        g.see(&acked(2));
        assert!(!g.closed);
        // a second error: what was asked before it no longer counts
        g.lost();
        g.see(&sent(3));
        g.lost();
        g.see(&acked(3));
        assert!(g.closed);
    }

    #[test]
    fn a_command_read_before_a_reconnect_never_reaches_the_device() {
        let publish = |body: &str| {
            Ok::<_, String>(Event::Incoming(Packet::Publish(rumqttc::Publish::new(
                "eg4_reader/inv/set/eq_time",
                QoS::AtLeastOnce,
                body,
            ))))
        };
        let events = vec![
            publish("first"),
            Err("connection reset".to_string()),
            publish("left over"),
            Ok(Event::Outgoing(Outgoing::Subscribe(2))),
            publish("still before the ack"),
            Ok(Event::Incoming(Packet::SubAck(rumqttc::SubAck {
                pkid: 2,
                return_codes: Vec::new(),
            }))),
            publish("new"),
        ];
        let (tx, rx) = std::sync::mpsc::channel();
        listen(
            events.into_iter(),
            &Outbox::new(),
            &AtomicU64::new(1),
            &[(Topics::new("inv"), tx)],
            "homeassistant/status",
            Duration::ZERO,
            || {},
        );
        let got: Vec<String> = rx.try_iter().map(|c| c.1).collect();
        assert_eq!(got, ["first", "new"]);
    }

    #[test]
    fn a_dead_transport_is_counted() {
        let ob = Outbox::new();
        ob.set_connected(true);
        let (stop, rx) = run_pump(&ob, 1);
        drop(rx);
        ob.push("a", "1", false);
        let end = Instant::now() + Duration::from_secs(5);
        while ob.dropped() == 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(ob.dropped(), 1);
    }
}
