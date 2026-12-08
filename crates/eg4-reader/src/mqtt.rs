//! MQTT glue on `rumqttc` (sync client, plain TCP). Everything testable lives in
//! `discovery` and `device`; this file only moves messages.

use crate::config::MqttCfg;
use crate::device::Sink;
use crate::discovery::{BRIDGE_STATUS, Topics};
use crate::log;
use rumqttc::{Client, Event, LastWill, MqttOptions, Packet, QoS};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

/// A command for one device: the setting key and the payload text.
pub type Command = (String, String);

pub struct MqttSink(pub Client);

impl Sink for MqttSink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) {
        let qos = if retain {
            QoS::AtLeastOnce
        } else {
            QoS::AtMostOnce
        };
        // try_publish never blocks the poll loop when the broker is away.
        if let Err(e) = self
            .0
            .try_publish(topic, qos, retain, payload.as_bytes().to_vec())
        {
            log::debug(&format!("mqtt publish dropped: {e}"));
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
) -> (Client, Arc<AtomicU64>) {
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
    // Discovery for two inverters is a burst of several hundred messages sent in
    // one go; a small queue silently dropped part of it (found by the Home
    // Assistant testbench: entities missing or stuck unavailable). eero-reader
    // uses the same size.
    let (client, mut connection) = Client::new(opts, 4096);
    let generation = Arc::new(AtomicU64::new(1));
    let gen2 = Arc::clone(&generation);
    let c2 = client.clone();
    std::thread::spawn(move || {
        let mut failing = false;
        for ev in connection.iter() {
            match ev {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    log::info("mqtt connected");
                    failing = false;
                    gen2.fetch_add(1, Ordering::SeqCst);
                    let _ = c2.try_publish(BRIDGE_STATUS, QoS::AtLeastOnce, true, "online");
                    let _ = c2.try_subscribe(ha_status.as_str(), QoS::AtLeastOnce);
                    if subscribe_commands {
                        for (t, _) in &routes {
                            let _ = c2.try_subscribe(t.command_filter(), QoS::AtLeastOnce);
                        }
                    }
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if p.payload.len() > 128 || p.retain {
                        continue;
                    }
                    let body = String::from_utf8_lossy(&p.payload).into_owned();
                    if p.topic == ha_status {
                        if body.trim() == "online" {
                            gen2.fetch_add(1, Ordering::SeqCst);
                        }
                        continue;
                    }
                    for (t, tx) in &routes {
                        if let Some(key) = t.command_key(&p.topic) {
                            let _ = tx.send((key.to_string(), body.clone()));
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    if !failing {
                        log::warn(&format!("mqtt connection problem: {e}; retrying"));
                        failing = true;
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
            }
        }
    });
    (client, generation)
}
