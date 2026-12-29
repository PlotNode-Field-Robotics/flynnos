//! The program: `--once` prints one reading; otherwise it runs as a service.

use crate::config::{Broker, Config};
use crate::entities::{self, BRIDGE, PREFIX};
use crate::pace::{self, Analog, Error, Query, Status};
use eg4_reader::log;
use eg4_reader::modbus::Transport;
use eg4_reader::serial::Serial;
use rumqttc::{Client, Event, LastWill, MqttOptions, Packet, QoS};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const USAGE: &str = "\
sok-reader: SOK 48 V battery to MQTT / Home Assistant (reads only)

usage:
  sok-reader --config FILE          run the service (the add-on does this)
  sok-reader --config FILE --once   read once, print, exit
";
/// Time allowed for one reply. A reply takes about 0.15 s at 9600 baud.
const REPLY: Duration = Duration::from_millis(1500);
/// Failed polls in a row before the readings are marked unavailable.
const LOST_AFTER: u32 = 3;
/// Failed polls in a row before the port is opened again.
const REOPEN_EVERY: u32 = 6;

pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (path, once) = match args[..] {
        ["--config", p] => (p, false),
        ["--config", p, "--once"] => (p, true),
        ["--version"] => {
            println!("sok-reader {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        _ => {
            eprint!("{USAGE}");
            return 2;
        }
    };
    let run = || {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("cannot read options: {e}"))?;
        let cfg = Config::parse(&text)?;
        if once {
            let mut port = Serial::open(&cfg.port).map_err(|e| e.to_string())?;
            let (a, s) = poll(&mut port, cfg.address).map_err(|e| e.to_string())?;
            println!("{:#}", entities::state(&a, &s));
            return Ok(());
        }
        serve(&cfg, &Broker::from_env(|k| std::env::var(k).ok())?);
        Ok::<(), String>(())
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            log::error(&e);
            1
        }
    }
}

/// One full reading. Both halves must be good, so a state never mixes ages.
fn poll<T: Transport>(line: &mut T, address: u8) -> Result<(Analog, Status), Error> {
    let a = Analog::decode(&pace::ask(line, address, Query::Analog, REPLY)?)?;
    let s = Status::decode(&pace::ask(line, address, Query::Status, REPLY)?)?;
    Ok((a, s))
}

#[derive(Debug, PartialEq, Eq)]
enum Change {
    /// First good reading, or good again after being lost.
    Up,
    /// The readings are no longer to be trusted.
    Lost,
    None,
}

/// Counts failed polls and says when the availability has to change.
#[derive(Default)]
struct Link {
    up: bool,
    failed: u32,
}

impl Link {
    fn see(&mut self, good: bool) -> Change {
        if good {
            self.failed = 0;
            if !std::mem::replace(&mut self.up, true) {
                return Change::Up;
            }
        } else {
            self.failed = self.failed.saturating_add(1);
            if self.failed >= LOST_AFTER && std::mem::replace(&mut self.up, false) {
                return Change::Lost;
            }
        }
        Change::None
    }
}

struct Mqtt {
    client: Client,
    connected: Arc<AtomicBool>,
    /// Goes up when discovery has to be sent again.
    announce: Arc<AtomicU64>,
}

impl Mqtt {
    fn connect(broker: &Broker) -> Mqtt {
        let mut o = MqttOptions::new("sok-reader", broker.host.clone(), broker.port);
        o.set_keep_alive(Duration::from_secs(30));
        if let Some((u, p)) = &broker.login {
            o.set_credentials(u.clone(), p.clone());
        }
        o.set_last_will(LastWill::new(BRIDGE, "offline", QoS::AtLeastOnce, true));
        let (client, mut events) = Client::new(o, 256);
        let connected = Arc::new(AtomicBool::new(false));
        let announce = Arc::new(AtomicU64::new(0));
        let (up, again, c) = (connected.clone(), announce.clone(), client.clone());
        std::thread::spawn(move || {
            let birth = format!("{PREFIX}/status");
            for ev in events.iter() {
                match ev {
                    Ok(Event::Incoming(Packet::ConnAck(_))) => {
                        log::info("mqtt connected");
                        let _ = c.try_subscribe(birth.as_str(), QoS::AtLeastOnce);
                        up.store(true, Ordering::SeqCst);
                        again.fetch_add(1, Ordering::SeqCst);
                    }
                    // Home Assistant started: it wants the entity list again
                    Ok(Event::Incoming(Packet::Publish(p)))
                        if p.topic == birth && p.payload.as_ref() == b"online" =>
                    {
                        again.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if up.swap(false, Ordering::SeqCst) {
                            log::warn(&format!("mqtt connection lost: {e}"));
                        }
                        std::thread::sleep(Duration::from_secs(5));
                    }
                }
            }
        });
        Mqtt {
            client,
            connected,
            announce,
        }
    }

    /// Nothing is queued while the broker is away: old readings are not worth
    /// sending later, and everything is sent again on the next connection.
    fn send(&self, topic: &str, payload: &str) {
        if self.connected.load(Ordering::SeqCst)
            && let Err(e) = self.client.publish(topic, QoS::AtLeastOnce, true, payload)
        {
            log::warn(&format!("mqtt publish failed: {e}"));
        }
    }
}

fn serve(cfg: &Config, broker: &Broker) {
    log::info(&format!(
        "starting: {}, address {}, every {} s, reads only",
        cfg.name,
        cfg.address,
        cfg.poll.as_secs()
    ));
    let mqtt = Mqtt::connect(broker);
    let avail = entities::availability_topic(&cfg.slug);
    let state = entities::state_topic(&cfg.slug);
    let word = |up: bool| if up { "online" } else { "offline" };
    let mut port: Option<Serial> = None;
    let mut link = Link::default();
    let mut announced = 0;
    loop {
        let started = Instant::now();
        let result = match &mut port {
            Some(p) => poll(p, cfg.address),
            None => match Serial::open(&cfg.port) {
                Ok(p) => poll(port.insert(p), cfg.address),
                Err(e) => Err(Error::Line(e.to_string())),
            },
        };
        // free the port between polls, so `--once` works beside the service
        if let Some(p) = &mut port {
            p.release();
        }
        let now = mqtt.announce.load(Ordering::SeqCst);
        let again = now != announced;
        announced = now;
        if again {
            for (t, p) in entities::discovery(cfg) {
                mqtt.send(&t, &p);
            }
        }
        // the state goes first, so "online" never shows an old one
        match &result {
            Ok((a, s)) => mqtt.send(&state, &entities::state(a, s).to_string()),
            Err(e) if link.failed == 0 => log::warn(&format!("{}: {e}", cfg.name)),
            Err(e) => log::debug(&format!("{}: {e}", cfg.name)),
        }
        if again {
            // a new connection starts from what this poll said: the retained
            // state may be from before an outage or from the last run
            link.up = result.is_ok();
            mqtt.send(&avail, word(link.up));
            mqtt.send(BRIDGE, "online");
        }
        match link.see(result.is_ok()) {
            Change::Up => {
                log::info(&format!("{}: reading", cfg.name));
                mqtt.send(&avail, word(true));
            }
            Change::Lost => {
                log::warn(&format!("{}: no readings", cfg.name));
                mqtt.send(&avail, word(false));
            }
            Change::None => {}
        }
        if link.failed > 0 && link.failed.is_multiple_of(REOPEN_EVERY) {
            port = None;
        }
        // a new connection does not wait for the next poll
        while started.elapsed() < cfg.poll && mqtt.announce.load(Ordering::SeqCst) == announced {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pace::tests::{ANALOG, STATUS, fake};

    #[test]
    fn one_poll_sends_exactly_the_two_read_requests() {
        let mut f = fake(&[ANALOG, STATUS]);
        poll(&mut f, 15).unwrap();
        assert_eq!(
            f.sent,
            [
                pace::request(15, Query::Analog),
                pace::request(15, Query::Status)
            ]
        );
    }

    #[test]
    fn half_a_reading_is_no_reading() {
        assert!(poll(&mut fake(&[ANALOG, b"~2500\r"]), 15).is_err());
    }

    #[test]
    fn availability_changes_after_three_failures_and_on_recovery() {
        let mut l = Link::default();
        let seen: Vec<Change> = [false, false, false, true, true, false, false, true]
            .into_iter()
            .map(|g| l.see(g))
            .collect();
        use Change::{None as N, Up};
        assert_eq!(seen, [N, N, N, Up, N, N, N, N]);
        assert_eq!(
            [l.see(false), l.see(false), l.see(false)],
            [N, N, Change::Lost]
        );
        assert_eq!([l.see(false), l.see(true)], [N, Up]);
    }
}
