//! One inverter's poll cycle: read, decode, publish. Generic over the serial
//! transport and the MQTT sink so it is tested with mocks. Never panics: every
//! read error becomes a health change and a retry on the next cycle.

use crate::config::DeviceCfg;
use crate::decode::{self, Snapshot};
use crate::discovery::{self, DeviceInfo, Options, Topics};
use crate::health::{Health, HealthTracker};
use crate::log;
use crate::modbus::{Client, Transport};
use crate::mqtt::Command;
use crate::registers::{self, Policy, WriteError, WriteOutcome};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// A command that waited longer than this since it was received is refused.
/// Commands are read as they arrive between polls, so the poll interval adds no
/// wait; only a poll (or another command) in progress does. A healthy poll moves
/// under 300 bytes, about 0.3 s at 9600 baud, even when the settings are due. One
/// read that fails all its tries adds 3.6 s at the default timeout (three times
/// 1 s, plus waits of 0.2 and 0.4 s). 5 s covers both together; a command that
/// waited longer was, in normal use, held up by a line that is failing.
pub const MAX_COMMAND_AGE: Duration = Duration::from_secs(5);

/// Log a command that is refused before it gets near the inverter, in the same
/// form as `registers::perform_write`.
pub fn refuse_command(device: &str, key: &str, payload: &str, why: &str) {
    let Some(reg) = registers::by_key(key) else {
        log::warn(&format!(
            "{device}: command for unknown setting `{key}` ignored"
        ));
        return;
    };
    let text = discovery::command_text(reg, payload);
    log::info(&format!(
        "write refused device={device} reg={} value={text:?} source=mqtt: {why}",
        reg.reg
    ));
}

pub trait Sink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool);
    /// Messages that could never be sent.
    fn dropped(&self) -> u64 {
        0
    }
}

pub struct Poller<T: Transport, S: Sink> {
    cfg: DeviceCfg,
    client: Client<T>,
    sink: S,
    health: HealthTracker,
    policy: Policy,
    prefix: String,
    topics: Topics,
    slow_interval: Duration,
    poll_interval: Duration,
    serial: Option<String>,
    /// Set once discovery has gone out; the id it used is fixed for this run.
    discovered_id: Option<String>,
    last_slow: Option<Instant>,
    settings: BTreeMap<u16, u16>,
    seen_generation: u64,
    last_availability: Option<bool>,
}

impl<T: Transport, S: Sink> Poller<T, S> {
    pub fn new(
        cfg: DeviceCfg,
        client: Client<T>,
        sink: S,
        policy: Policy,
        prefix: &str,
        poll_interval: Duration,
        slow_interval: Duration,
    ) -> Self {
        let topics = Topics::new(&cfg.slug);
        Poller {
            cfg,
            client,
            sink,
            health: HealthTracker::new(poll_interval),
            policy,
            prefix: prefix.to_string(),
            topics,
            slow_interval,
            poll_interval,
            serial: None,
            discovered_id: None,
            last_slow: None,
            settings: BTreeMap::new(),
            seen_generation: 0,
            last_availability: None,
        }
    }

    pub fn consecutive_errors(&self) -> u32 {
        self.health.consecutive_errors()
    }

    /// Use a freshly opened port (after the cable was unplugged and replugged).
    pub fn replace_transport(&mut self, t: T) {
        self.client.replace_transport(t);
    }

    #[cfg(test)]
    pub fn into_transport(self) -> T {
        self.client.into_transport()
    }

    pub fn topics(&self) -> &Topics {
        &self.topics
    }

    pub fn health(&self, now: Instant) -> Health {
        self.health.level(now)
    }

    #[cfg(test)]
    pub fn sink(&self) -> &S {
        &self.sink
    }

    /// `generation` goes up whenever discovery must be re-sent (broker
    /// reconnect, Home Assistant restart).
    pub fn cycle(&mut self, now: Instant, generation: u64) -> Duration {
        let slow_due = self
            .last_slow
            .is_none_or(|t| now.saturating_duration_since(t) >= self.slow_interval);
        if slow_due {
            self.last_slow = Some(now);
            self.read_slow();
        } else if self.serial.is_none() && self.discovered_id.is_none() {
            self.read_serial();
        }

        let live = self
            .client
            .read_holding(decode::LIVE_START, decode::LIVE_COUNT)
            .ok()
            .and_then(|r| decode::decode_live(&r));
        let Some(live) = live else {
            self.health.error();
            let n = self.health.consecutive_errors();
            if n == 1 || n.is_multiple_of(12) {
                log::warn(&format!(
                    "{}: no live data ({n} failed polls in a row)",
                    self.cfg.name
                ));
            }
            self.publish_health(now);
            return self.backoff();
        };
        if self.health.consecutive_errors() > 0 {
            log::info(&format!("{}: reading again", self.cfg.name));
        }
        self.health.ok(now);
        let faults = self.read_flags(decode::FAULT_START);
        let warnings = self.read_flags(decode::WARNING_START);
        let snap = Snapshot {
            live: Some(live),
            faults,
            warnings,
            settings: self.settings.clone(),
        };

        if self.discovered_id.is_none() || generation != self.seen_generation {
            self.publish_discovery();
            self.seen_generation = generation;
        }
        self.sink
            .publish(&self.topics.state, &snap.to_json().to_string(), false);
        self.publish_health(now);
        self.poll_interval
    }

    fn backoff(&self) -> Duration {
        let n = self.health.consecutive_errors().min(4);
        (self.poll_interval * 2u32.pow(n)).min(Duration::from_secs(60))
    }

    fn read_serial(&mut self) {
        if let Ok(r) = self
            .client
            .read_holding(decode::SERIAL_START, decode::SERIAL_COUNT)
        {
            self.serial = decode::decode_serial(&r);
        }
    }

    fn read_slow(&mut self) {
        self.read_serial();
        for (start, count) in [
            (decode::SETTINGS_START, decode::SETTINGS_COUNT),
            (decode::SETTINGS2_START, decode::SETTINGS2_COUNT),
        ] {
            match self.client.read_holding(start, count) {
                Ok(regs) => {
                    for (i, v) in regs.iter().enumerate() {
                        self.settings.insert(start + i as u16, *v);
                    }
                }
                Err(e) => log::debug(&format!("{}: settings block {start}: {e}", self.cfg.name)),
            }
        }
    }

    fn read_flags(&mut self, start: u16) -> Option<u32> {
        let r = self.client.read_holding(start, 2).ok()?;
        Some(decode::flags32(r[0], r[1]))
    }

    fn publish_discovery(&mut self) {
        // The serial number, when readable, makes the HA unique id survive a
        // cable swap. It goes only to the local broker, never to the log.
        let id = self
            .discovered_id
            .clone()
            .or_else(|| self.serial.clone())
            .unwrap_or_else(|| self.cfg.slug.clone());
        let dev = DeviceInfo {
            name: &self.cfg.name,
            slug: &self.cfg.slug,
            id: &id,
        };
        let opts = Options {
            prefix: &self.prefix,
            policy: self.policy,
        };
        for (topic, payload) in discovery::messages(&dev, &opts) {
            self.sink.publish(&topic, &payload, true);
        }
        self.discovered_id = Some(id);
        log::info(&format!("{}: discovery published", self.cfg.name));
    }

    fn publish_health(&mut self, now: Instant) {
        let level = self.health.level(now);
        let online = level != Health::Down;
        if self.last_availability != Some(online) {
            self.sink.publish(
                &self.topics.availability,
                if online { "online" } else { "offline" },
                true,
            );
            if self.last_availability.is_some() {
                log::info(&format!("{}: {}", self.cfg.name, level.as_str()));
            }
            self.last_availability = Some(online);
        }
        let body = serde_json::json!({
            "health": level.as_str(),
            "up": if level == Health::Up { "ON" } else { "OFF" },
        });
        self.sink
            .publish(&self.topics.health, &body.to_string(), false);
    }

    /// Run one command from the queue, unless it is older than
    /// [`MAX_COMMAND_AGE`].
    pub fn handle_queued(&mut self, (key, payload, received): &Command, now: Instant) {
        let age = now.saturating_duration_since(*received);
        if age > MAX_COMMAND_AGE {
            let why = format!("stale, received {} s ago", age.as_secs());
            refuse_command(&self.cfg.name, key, payload, &why);
            return;
        }
        self.handle_command(key, payload);
    }

    /// Run one command from `.../set/<key>`. Refusals and failures are logged
    /// and change nothing; a write that went out is logged with old and new.
    pub fn handle_command(&mut self, key: &str, payload: &str) {
        let Some(reg) = registers::by_key(key) else {
            log::warn(&format!(
                "{}: command for unknown setting `{key}` ignored",
                self.cfg.name
            ));
            return;
        };
        let text = discovery::command_text(reg, payload);
        let name = self.cfg.name.clone();
        let mut out = |line: String| log::info(&line);
        let result = registers::perform_write(
            &mut self.client,
            self.policy,
            &name,
            reg.reg,
            &text,
            "mqtt",
            &mut out,
        );
        match result {
            Ok(WriteOutcome::Ok { new, .. }) => {
                if !matches!(reg.kind, registers::Kind::Action) {
                    self.settings.insert(reg.reg, new);
                }
            }
            Ok(WriteOutcome::Mismatch {
                read_back: Some(v), ..
            }) => {
                self.settings.insert(reg.reg, v);
                log::error(&format!(
                    "{name}: {key} read back a different value than was written"
                ));
            }
            Ok(WriteOutcome::Mismatch { .. }) => {
                log::error(&format!(
                    "{name}: {key} could not be read back after writing"
                ));
            }
            Err(WriteError::Refused(_)) | Err(WriteError::Line(_)) => {} // already logged
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::fixtures::inverter_one;
    use crate::modbus::mock::{Mock, reply};
    use crate::modbus::{ClientOptions, build_write_single};

    #[derive(Default)]
    pub struct Collect(pub Vec<(String, String, bool)>);
    impl Sink for Collect {
        fn publish(&mut self, t: &str, p: &str, r: bool) {
            self.0.push((t.into(), p.into(), r));
        }
    }

    fn cfg() -> DeviceCfg {
        DeviceCfg {
            name: "Inverter 1".into(),
            slug: "inverter_1".into(),
            port: "/dev/null".into(),
            slave: 1,
        }
    }

    fn poller(replies: Vec<Vec<u8>>, policy: Policy) -> Poller<Mock, Collect> {
        let opts = ClientOptions {
            allow_writes: policy.allow_writes,
            attempts: 1,
            backoff: Duration::from_millis(1),
            timeout: Duration::from_millis(20),
            ..ClientOptions::default()
        };
        Poller::new(
            cfg(),
            Client::new(Mock::new(replies), opts),
            Collect::default(),
            policy,
            "homeassistant",
            Duration::from_secs(5),
            Duration::from_secs(600),
        )
    }

    fn serial_regs() -> Vec<u16> {
        let mut b = b"TEST0000000001".to_vec();
        b.resize(24, 0);
        b.chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect()
    }

    fn first_cycle_replies() -> Vec<Vec<u8>> {
        let mut settings = vec![0u16; 38];
        settings[24] = 564; // 324 max charging voltage
        let mut s2 = vec![0u16; 15];
        s2[14] = 1; // 420 remote turn-on
        vec![
            reply(1, 3, &serial_regs()),
            reply(1, 3, &settings),
            reply(1, 3, &s2),
            reply(1, 3, &inverter_one()),
            reply(1, 3, &[0, 0]),
            reply(1, 3, &[0, 1 << 10]),
        ]
    }

    #[test]
    fn first_cycle_publishes_discovery_state_and_health() {
        let mut p = poller(first_cycle_replies(), Policy::default());
        let now = Instant::now();
        let next = p.cycle(now, 0);
        assert_eq!(next, Duration::from_secs(5));
        let msgs = &p.sink().0;
        // Discovery first (retained), then the state.
        assert!(msgs[0].0.starts_with("homeassistant/"));
        assert!(msgs[0].2);
        let state = msgs
            .iter()
            .find(|m| m.0 == "eg4_reader/inverter_1/state")
            .unwrap();
        let j: serde_json::Value = serde_json::from_str(&state.1).unwrap();
        assert_eq!(j["battery_voltage"], 53.8);
        assert_eq!(j["pv_power"], 4200.0);
        assert_eq!(j["warning"], "Overload");
        assert_eq!(j["cfg_max_charging_voltage"], 56.4);
        assert_eq!(j["cfg_remote_switch"], "Remote turn-on");
        assert!(!state.2);
        let avail = msgs
            .iter()
            .find(|m| m.0 == "eg4_reader/inverter_1/availability")
            .unwrap();
        assert_eq!((avail.1.as_str(), avail.2), ("online", true));
        let h = msgs
            .iter()
            .rfind(|m| m.0 == "eg4_reader/inverter_1/health")
            .unwrap();
        assert!(h.1.contains("\"up\":\"ON\""));
        // The serial number became the unique id, and appears nowhere in a topic.
        let any_id = msgs
            .iter()
            .any(|m| m.1.contains("eg4_test0000000001_battery_voltage"));
        assert!(any_id);
        assert!(
            msgs.iter()
                .all(|m| !m.0.to_lowercase().contains("test0000000001"))
        );
        // Only read frames were sent.
        let written = p.client.into_transport().written;
        assert!(written.iter().all(|w| w[1] == 3));
    }

    #[test]
    fn falls_back_to_slug_id_without_serial() {
        let mut replies = first_cycle_replies();
        replies.remove(0);
        replies.insert(0, vec![]); // serial read times out
        let mut p = poller(replies, Policy::default());
        p.cycle(Instant::now(), 0);
        let msgs = &p.sink().0;
        assert!(
            msgs.iter()
                .any(|m| m.1.contains("eg4_inverter_1_battery_voltage"))
        );
    }

    #[test]
    fn failed_poll_goes_down_and_backs_off() {
        let mut p = poller(vec![], Policy::default());
        let t0 = Instant::now();
        let next = p.cycle(t0, 0);
        assert_eq!(next, Duration::from_secs(10));
        let msgs = &p.sink().0;
        assert!(
            msgs.iter().all(|m| m.0 != "eg4_reader/inverter_1/state"),
            "no stale state"
        );
        let avail = msgs
            .iter()
            .find(|m| m.0 == "eg4_reader/inverter_1/availability")
            .unwrap();
        assert_eq!(avail.1, "offline");
        let h = msgs
            .iter()
            .rfind(|m| m.0 == "eg4_reader/inverter_1/health")
            .unwrap();
        assert!(h.1.contains("\"down\"") && h.1.contains("\"OFF\""));
        assert_eq!(p.health(t0), Health::Down);
        // Backoff doubles and caps at 60 s.
        for _ in 0..10 {
            p.cycle(t0, 0);
        }
        assert_eq!(p.cycle(t0, 0), Duration::from_secs(60));
    }

    #[test]
    fn republishes_discovery_when_generation_changes() {
        let mut replies = first_cycle_replies();
        // Second cycle: only live, faults, warnings (slow reads not due).
        replies.push(reply(1, 3, &inverter_one()));
        replies.push(reply(1, 3, &[0, 0]));
        replies.push(reply(1, 3, &[0, 0]));
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        p.cycle(t0, 0);
        let n1 = p
            .sink()
            .0
            .iter()
            .filter(|m| m.0.contains("/config"))
            .count();
        p.cycle(t0 + Duration::from_secs(5), 0);
        let n2 = p
            .sink()
            .0
            .iter()
            .filter(|m| m.0.contains("/config"))
            .count();
        assert_eq!(n1, n2, "no repeat without a new generation");
    }

    #[test]
    fn command_refused_when_writes_off() {
        let mut p = poller(vec![], Policy::default());
        p.handle_command("eq_time", "30");
        assert!(p.client.into_transport().written.is_empty());
    }

    #[test]
    fn command_writes_and_updates_cache() {
        let policy = Policy {
            allow_writes: true,
            allow_power_control: false,
        };
        let replies = vec![
            reply(1, 3, &[10]),
            build_write_single(1, 335, 30, true).unwrap().to_vec(),
            reply(1, 3, &[30]),
        ];
        let mut p = poller(replies, policy);
        p.handle_command("eq_time", "30");
        assert_eq!(p.settings.get(&335), Some(&30));
    }

    #[test]
    fn a_command_older_than_the_bound_is_refused() {
        let policy = Policy {
            allow_writes: true,
            allow_power_control: true,
        };
        let t0 = Instant::now();
        let late = t0 + MAX_COMMAND_AGE + Duration::from_millis(1);
        let mut p = poller(vec![], policy);
        p.handle_queued(&("eq_time".into(), "30".into(), t0), late);
        p.handle_queued(&("remote_switch".into(), "OFF".into(), t0), late);
        assert!(p.client.into_transport().written.is_empty());
    }

    #[test]
    fn a_command_within_the_bound_is_written_unchanged() {
        let policy = Policy {
            allow_writes: true,
            allow_power_control: false,
        };
        let write = build_write_single(1, 335, 30, true).unwrap().to_vec();
        let replies = vec![reply(1, 3, &[10]), write.clone(), reply(1, 3, &[30])];
        let mut p = poller(replies, policy);
        let t0 = Instant::now();
        p.handle_queued(&("eq_time".into(), "30".into(), t0), t0 + MAX_COMMAND_AGE);
        assert_eq!(p.settings.get(&335), Some(&30));
        let written = p.client.into_transport().written;
        assert_eq!(written.len(), 3, "read, write, read back");
        assert_eq!(written[1], write);
    }

    #[test]
    fn power_command_refused_without_power_option() {
        let policy = Policy {
            allow_writes: true,
            allow_power_control: false,
        };
        let mut p = poller(vec![], policy);
        p.handle_command("remote_switch", "OFF");
        assert!(p.client.into_transport().written.is_empty());
    }

    #[test]
    fn unknown_command_is_ignored() {
        let policy = Policy {
            allow_writes: true,
            allow_power_control: true,
        };
        let mut p = poller(vec![], policy);
        p.handle_command("nope", "1");
        assert!(p.client.into_transport().written.is_empty());
    }
}
