//! The MQTT side: plain TCP (a LAN broker, no TLS), a last will on the
//! availability topic, retained configs, and two small threads.
//!
//! - the **link** thread drives the connection (keep-alives, reconnects) and
//!   never does slow work, so a slow `systemctl` cannot drop the link;
//! - the **publisher** thread collects and publishes on its schedule.
//!
//! It publishes only, with one exception: with `[ha_export] install_unit` set
//! it subscribes to the single Install topic (never a wildcard) and hands what
//! arrives to [`crate::update::Gate`], which acts on one exact payload and
//! drops everything else. With it unset (the default) it sends no SUBSCRIBE,
//! so no command topic can reach it.

use crate::collect::Collector;
use crate::config::{Connection, HaExport};
use crate::entities::{SERVICES_EVERY_S, STATUS_EVERY_S, availability};
use crate::publish::{Exporter, OFFLINE, Sink};
use crate::update::{self, Gate, Installer, Outcome};
use rumqttc::{Client, Event, LastWill, MqttOptions, Outgoing, Packet, QoS};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// What the daemon gives the publisher: its shutdown and its log. Log
/// messages never carry a password.
pub trait Host: Send + Sync {
    /// Sleep up to `d`; true when shutdown was requested meanwhile.
    fn sleep(&self, d: Duration) -> bool;
    fn log(&self, level: Level, msg: &str);
}

struct MqttSink(Client);

impl Sink for MqttSink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> bool {
        self.0
            .try_publish(topic, QoS::AtLeastOnce, retain, payload.as_bytes())
            .is_ok()
    }
}

/// The client options, last will included. The password is handed to the
/// client here and nowhere else.
fn options(cfg: &HaExport, conn: &Connection) -> MqttOptions {
    let mut o = MqttOptions::new(conn.client_id.clone(), conn.host.clone(), conn.port);
    o.set_keep_alive(Duration::from_secs(30));
    o.set_clean_session(true);
    if let Some(u) = &conn.username {
        o.set_credentials(u.clone(), conn.password.as_ref().map_or("", |p| p.expose()));
    }
    o.set_last_will(LastWill::new(
        availability(cfg),
        OFFLINE,
        QoS::AtLeastOnce,
        true,
    ));
    o
}

/// A short, secret-free reason for a connection error.
pub(crate) fn why(e: &rumqttc::ConnectionError) -> String {
    use rumqttc::ConnectionError as E;
    match e {
        E::Io(e) => format!("network error ({:?})", e.kind()),
        E::ConnectionRefused(code) => format!("the broker refused the login ({code:?})"),
        E::NetworkTimeout | E::FlushTimeout => "timed out".into(),
        _ => "connection problem".into(),
    }
}

/// The first reconnect wait and the longest, in tenths of a second.
/// The most often a refused Install press is written to the log.
const REFUSAL_LOG_EVERY: Duration = Duration::from_secs(60);
const RETRY_FIRST_100MS: u32 = 50;
const RETRY_MAX_100MS: u32 = 600;

fn next_wait(w: u32) -> u32 {
    (w * 2).min(RETRY_MAX_100MS)
}

pub(crate) fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// What the link thread does with the one topic it may subscribe to: the
/// client to subscribe with (on every connect, because the session is clean)
/// and what to do with each message that arrives.
pub(crate) struct Inbox {
    pub client: Client,
    pub topics: Vec<String>,
    pub on_publish: Box<dyn Fn(&rumqttc::Publish) + Send>,
}

/// The link thread: drives the connection (keep-alives, reconnects), raises
/// `connected` and `announce` on every ConnAck, backs off between failed
/// tries, and stops when `finished` is set or the client says disconnect.
/// `label` starts its log lines. Shared by the two publishers. `inbox` is
/// `None` for a publisher that subscribes to nothing (the CI one, and this
/// one with the Install button off).
// one shared thread body for both publishers; a struct for eight plain
// handles would only move the list
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_link(
    thread_name: &str,
    label: &'static str,
    mut link: rumqttc::Connection,
    connected: Arc<AtomicBool>,
    announce: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    host: Arc<dyn Host>,
    inbox: Option<Inbox>,
) -> Result<JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            let mut down = false;
            // wait before the next try: 5 s, doubling to a minute, back
            // to 5 s once connected (a broker that is gone for days costs
            // one connect a minute)
            let mut wait_100ms = RETRY_FIRST_100MS;
            while !finished.load(Ordering::SeqCst) {
                match link.recv_timeout(Duration::from_millis(500)) {
                    Ok(Ok(Event::Incoming(Packet::ConnAck(_)))) => {
                        connected.store(true, Ordering::SeqCst);
                        announce.store(true, Ordering::SeqCst);
                        if let Some(i) = &inbox {
                            for t in &i.topics {
                                let _ = i.client.try_subscribe(t.as_str(), QoS::AtLeastOnce);
                            }
                        }
                        if down {
                            host.log(Level::Info, &format!("{label}: connected"));
                        }
                        down = false;
                        wait_100ms = RETRY_FIRST_100MS;
                    }
                    Ok(Ok(Event::Incoming(Packet::Publish(p)))) => {
                        if let Some(i) = &inbox {
                            (i.on_publish)(&p);
                        }
                    }
                    Ok(Ok(Event::Outgoing(Outgoing::Disconnect))) => break,
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => {
                        connected.store(false, Ordering::SeqCst);
                        if !down {
                            host.log(
                                Level::Warn,
                                &format!("{label}: not connected: {}; retrying", why(&e)),
                            );
                        }
                        down = true;
                        // the client retries on the next poll; wait first
                        for _ in 0..wait_100ms {
                            if finished.load(Ordering::SeqCst) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        wait_100ms = next_wait(wait_100ms);
                    }
                    Err(rumqttc::RecvTimeoutError::Timeout) => {}
                    Err(rumqttc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .map_err(|e| format!("cannot start the {thread_name} thread: {e}"))
}

/// Start the publisher. Returns the threads to join once shutdown is
/// requested (they stop by themselves then). Nothing connects unless
/// `cfg.enabled`; the caller checks that first.
///
/// `installer` is what the Install button starts; it is needed exactly when
/// `cfg.install_unit` is set.
pub fn start(
    cfg: HaExport,
    collector: Collector,
    version: &'static str,
    host: Arc<dyn Host>,
    installer: Option<Arc<dyn Installer>>,
) -> Result<Vec<JoinHandle<()>>, String> {
    let conn = cfg.connection()?;
    let (client, link) = Client::new(options(&cfg, &conn), 512);
    drop(conn); // the password lives on only inside the client now
    let connected = Arc::new(AtomicBool::new(false));
    let announce = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let available = Arc::new(AtomicBool::new(false));
    let topics = update::subscriptions(&cfg);
    let inbox = if topics.is_empty() {
        None
    } else {
        let installer = installer.ok_or("install_unit is set but there is no installer")?;
        let gate = Arc::new(Gate::new(&cfg, installer, available.clone()));
        let command_topic = update::command_topic(&cfg);
        let (queue, work) = std::sync::mpsc::sync_channel::<(String, Vec<u8>, bool, bool)>(1);
        let log_host = host.clone();
        std::thread::Builder::new()
            .name("ha-export-install".into())
            .spawn(move || {
                // the "refused" lines (no newer build, too soon) are logged
                // once per window, so they cannot flood the log either
                let mut last_refusal: Option<Instant> = None;
                while let Ok((topic, payload, retain, dup)) = work.recv() {
                    let (level, msg) = match gate.handle(&topic, &payload, retain, dup, now_epoch())
                    {
                        Outcome::Ignored => continue,
                        Outcome::Started => (
                            Level::Info,
                            "home assistant export: Install pressed; the update was started"
                                .to_string(),
                        ),
                        o @ (Outcome::NoUpdate | Outcome::Cooling) => {
                            let now = Instant::now();
                            if last_refusal
                                .is_some_and(|t| now.duration_since(t) < REFUSAL_LOG_EVERY)
                            {
                                continue;
                            }
                            last_refusal = Some(now);
                            let why = if o == Outcome::NoUpdate {
                                "no newer build is known; nothing started"
                            } else {
                                "pressed again too soon; ignored"
                            };
                            (
                                Level::Warn,
                                format!("home assistant export: Install pressed but {why}"),
                            )
                        }
                        Outcome::Failed(e) => (
                            Level::Error,
                            format!("home assistant export: could not start the update: {e}"),
                        ),
                    };
                    log_host.log(level, &msg);
                }
            })
            .map_err(|e| format!("could not start the install worker: {e}"))?;
        Some(Inbox {
            client: client.clone(),
            topics,
            on_publish: Box::new(move |p| {
                // anything but the one exact command is dropped here, on the
                // link thread, without a trace; only a real press leaves it
                // (starting the unit can take a moment, so not on this thread)
                if update::parse_command(&command_topic, &p.topic, &p.payload, p.retain, p.dup)
                    .is_none()
                {
                    return;
                }
                // one worker and a one-place queue: a flood of presses from a
                // broker client cannot start threads or fill the log, it just
                // finds the queue full and is dropped
                let _ = queue.try_send((p.topic.clone(), p.payload.to_vec(), p.retain, p.dup));
            }),
        })
    };

    let link_thread = spawn_link(
        "ha-export-link",
        "home assistant export",
        link,
        connected.clone(),
        announce.clone(),
        finished.clone(),
        host.clone(),
        inbox,
    )?;

    let publisher = std::thread::Builder::new()
        .name("ha-export".into())
        .spawn(move || {
            let disconnect = client.clone();
            let mut ex = Exporter::new(cfg, MqttSink(client), collector, version)
                .with_host(host.clone())
                .with_update_flag(available);
            if let Some(f) = crate::announced::service_file("ha-export-announced.txt") {
                ex = ex.with_state_file(f);
            }
            let (mut next_status, mut next_services) = (Instant::now(), Instant::now());
            loop {
                if connected.load(Ordering::SeqCst) {
                    let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let now = Instant::now();
                        if announce.swap(false, Ordering::SeqCst) {
                            ex.on_connect(now_epoch());
                            next_status = now + Duration::from_secs(STATUS_EVERY_S);
                            next_services = now + Duration::from_secs(SERVICES_EVERY_S);
                            return;
                        }
                        if now >= next_services {
                            ex.tick_services();
                            next_services = now + Duration::from_secs(SERVICES_EVERY_S);
                        }
                        if now >= next_status {
                            ex.tick_status(now_epoch());
                            next_status = now + Duration::from_secs(STATUS_EVERY_S);
                        }
                    }));
                    if tick.is_err() {
                        host.log(
                            Level::Error,
                            "home assistant export: a tick panicked; continuing",
                        );
                    }
                }
                if host.sleep(Duration::from_secs(1)) {
                    break;
                }
            }
            if connected.load(Ordering::SeqCst) {
                ex.goodbye();
                let _ = disconnect.try_disconnect();
                // give the link thread a moment to flush the goodbye
                std::thread::sleep(Duration::from_millis(300));
            }
            finished.store(true, Ordering::SeqCst);
        })
        .map_err(|e| format!("cannot start the export thread: {e}"))?;

    Ok(vec![link_thread, publisher])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Password;

    #[test]
    fn options_carry_the_last_will_and_no_tls() {
        let cfg = HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            username: Some("u".into()),
            ..HaExport::default()
        };
        let conn = Connection {
            host: cfg.host.clone(),
            port: cfg.port,
            client_id: "flynnosd-ha-export".into(),
            username: Some("u".into()),
            password: Some(Password::new("hunter2-secret")),
        };
        let o = options(&cfg, &conn);
        let will = o.last_will().unwrap();
        assert_eq!(will.topic, "flynnos/arcade/availability");
        assert_eq!(&will.message[..], b"offline");
        assert!(will.retain);
        assert!(matches!(o.transport(), rumqttc::Transport::Tcp));
        assert_eq!(o.broker_address(), ("mqtt.example".to_string(), 1883));
    }

    #[test]
    fn reconnect_waits_double_to_a_minute() {
        let mut w = RETRY_FIRST_100MS;
        let mut seen = vec![w];
        for _ in 0..6 {
            w = next_wait(w);
            seen.push(w);
        }
        assert_eq!(seen, [50, 100, 200, 400, 600, 600, 600]);
    }

    #[test]
    fn error_reasons_carry_no_text_from_the_broker_or_the_login() {
        let e = rumqttc::ConnectionError::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "secret-detail",
        ));
        let w = why(&e);
        assert!(w.contains("ConnectionRefused") && !w.contains("secret-detail"));
    }
}
