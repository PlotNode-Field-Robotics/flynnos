//! MQTT glue on `rumqttc` (sync client, plain TCP, LAN broker). It publishes
//! and listens only for Home Assistant's birth message; no command topic is
//! subscribed, so nothing can write to eero through it.

use crate::config::MqttCfg;
use crate::log;
use crate::publish::{STATUS_TOPIC, Sink};
use rumqttc::{Client, Event, LastWill, MqttOptions, Packet, QoS};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

pub struct MqttSink {
    client: Client,
    connected: Arc<AtomicBool>,
}

impl Sink for MqttSink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) {
        if !self.connected.load(Ordering::SeqCst) {
            return;
        }
        let qos = if retain {
            QoS::AtLeastOnce
        } else {
            QoS::AtMostOnce
        };
        // try_publish never blocks the poll loop when the broker is away.
        if let Err(e) = self
            .client
            .try_publish(topic, qos, retain, payload.as_bytes().to_vec())
        {
            log::debug(&format!("mqtt publish dropped: {e}"));
        }
    }
}

pub struct Link {
    pub sink: MqttSink,
    /// Goes up on every (re)connect and when Home Assistant says it is online.
    pub generation: Arc<AtomicU64>,
    pub connected: Arc<AtomicBool>,
}

pub fn connect(cfg: &MqttCfg) -> Result<Link, String> {
    let mut opts = MqttOptions::new(cfg.client_id.clone(), cfg.host.clone(), cfg.port);
    opts.set_keep_alive(Duration::from_secs(30));
    if let Some(u) = &cfg.username {
        let pw = cfg.password()?;
        opts.set_credentials(u.clone(), pw.as_ref().map_or("", |p| p.expose()));
    }
    // The topology graph is bigger than rumqttc's 10 KiB default.
    opts.set_max_packet_size(16 * 1024, 2 * 1024 * 1024);
    opts.set_last_will(LastWill::new(
        STATUS_TOPIC,
        "offline",
        QoS::AtLeastOnce,
        true,
    ));
    let ha_status = format!("{}/status", cfg.discovery_prefix);
    let (client, mut connection) = Client::new(opts, 4096);
    let generation = Arc::new(AtomicU64::new(1));
    let connected = Arc::new(AtomicBool::new(false));
    let (gen2, conn2, c2) = (
        Arc::clone(&generation),
        Arc::clone(&connected),
        client.clone(),
    );
    std::thread::spawn(move || {
        let mut failing = false;
        for ev in connection.iter() {
            match ev {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    log::info("mqtt connected");
                    failing = false;
                    conn2.store(true, Ordering::SeqCst);
                    gen2.fetch_add(1, Ordering::SeqCst);
                    let _ = c2.try_subscribe(ha_status.as_str(), QoS::AtLeastOnce);
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if p.topic == ha_status && !p.retain && p.payload.as_ref() == b"online" {
                        gen2.fetch_add(1, Ordering::SeqCst);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    conn2.store(false, Ordering::SeqCst);
                    if !failing {
                        // the error text can name the broker; it never has the password
                        log::warn(&format!("mqtt connection problem: {e}; retrying"));
                        failing = true;
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
            }
        }
    });
    Ok(Link {
        sink: MqttSink {
            client,
            connected: Arc::clone(&connected),
        },
        generation,
        connected,
    })
}
