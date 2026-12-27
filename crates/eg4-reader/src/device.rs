//! One inverter's poll cycle: read, decode, publish. Generic over the serial
//! transport and the MQTT sink so it is tested with mocks. Never panics: every
//! read error becomes a health change and a retry on the next cycle.

use crate::clock::Stamp;
use crate::config::DeviceCfg;
use crate::decode::{self, Snapshot};
use crate::discovery::{self, DeviceInfo, Options, Topics};
use crate::health::{Health, HealthTracker};
use crate::log;
use crate::modbus::{Client, Error, Transport};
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

/// A read cycle that takes this long is called slow in the log and the health
/// message. A healthy one takes well under a second; this long means that
/// several reads ran into their timeout.
pub const SLOW_CYCLE: Duration = Duration::from_secs(10);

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

/// How often in a row a settings block may fail before its values are dropped.
/// The first failure is tried again on the next poll, not a slow interval later.
const SETTINGS_FAILURES: u32 = 2;

/// How often the inverter must answer that it has no serial number before the
/// config slug becomes the unique id. A read that fails is no answer.
const NO_SERIAL_ANSWERS: u32 = 3;

fn health_body(level: Health, note: Option<&str>) -> String {
    let mut body = serde_json::json!({
        "health": level.as_str(),
        "up": if level == Health::Up { "ON" } else { "OFF" },
    });
    if let Some(note) = note {
        body["note"] = note.into();
    }
    body.to_string()
}

/// Say that a device is not being read, before there is a poller for it. The
/// availability is retained, so this also replaces an "online" that an earlier
/// run left on the broker.
pub fn publish_down<S: Sink>(sink: &mut S, topics: &Topics) {
    sink.publish(&topics.availability, "offline", true);
    sink.publish(&topics.health, &health_body(Health::Down, None), false);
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
    /// Answers in a row that held no serial number.
    no_serial: u32,
    /// Good polls that had to leave discovery waiting for the serial number.
    id_waits: u32,
    /// Why the last serial number read got no answer.
    serial_error: Option<String>,
    slow_after: Duration,
    /// Slow read cycles in a row, and how long the last one took.
    slow_cycles: u32,
    last_took: Duration,
    /// Set once discovery has gone out; the id it used is fixed for this run.
    discovered_id: Option<String>,
    last_slow: Option<Instant>,
    /// Read the settings again on the next poll.
    slow_retry: bool,
    settings: BTreeMap<u16, u16>,
    /// Failed reads in a row of each settings block.
    settings_failures: [u32; 2],
    seen_generation: u64,
    /// The availability last sent and the generation it was sent for.
    last_availability: Option<(u64, bool)>,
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
            no_serial: 0,
            id_waits: 0,
            serial_error: None,
            slow_after: SLOW_CYCLE,
            slow_cycles: 0,
            last_took: Duration::ZERO,
            discovered_id: None,
            last_slow: None,
            slow_retry: false,
            settings: BTreeMap::new(),
            settings_failures: [0; 2],
            seen_generation: 0,
            last_availability: None,
        }
    }

    pub fn consecutive_errors(&self) -> u32 {
        self.health.consecutive_errors()
    }

    /// Let go of the port's lock before the same port is opened again.
    pub fn release_transport(&mut self) {
        self.client.release_transport();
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
        let started = Instant::now();
        let slow_due = self.slow_retry
            || self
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
            // A setting may be changed on the unit while it is not being read:
            // these show as unknown until they have been read again.
            self.settings.clear();
            // They are read in the cycle that ends the outage, not during it,
            // and a failure then is a first one, so it is tried again.
            self.settings_failures = [0; 2];
            self.slow_retry = false;
            let n = self.health.consecutive_errors();
            if n == 1 || n.is_multiple_of(12) {
                log::warn(&format!(
                    "{}: no live data ({n} failed polls in a row)",
                    self.cfg.name
                ));
            }
            self.time_cycle(started.elapsed());
            self.publish_health(now, generation);
            return self.backoff();
        };
        if self.health.consecutive_errors() > 0 {
            log::info(&format!("{}: reading again", self.cfg.name));
            // Read the settings before anything is published, whether or not
            // a settings read fell in the outage.
            if !slow_due {
                self.last_slow = Some(now);
                self.read_slow();
            }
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

        if (self.discovered_id.is_none() || generation != self.seen_generation)
            && self.publish_discovery()
        {
            self.seen_generation = generation;
        }
        self.sink
            .publish(&self.topics.state, &snap.to_json().to_string(), false);
        self.time_cycle(started.elapsed());
        self.publish_health(now, generation);
        self.poll_interval
    }

    fn time_cycle(&mut self, took: Duration) {
        self.last_took = took;
        if took < self.slow_after {
            self.slow_cycles = 0;
            return;
        }
        self.slow_cycles = self.slow_cycles.saturating_add(1);
        if self.slow_cycles == 1 || self.slow_cycles.is_multiple_of(12) {
            log::warn(&format!(
                "{}: slow read cycle, {} s ({} in a row)",
                self.cfg.name,
                took.as_secs(),
                self.slow_cycles
            ));
        }
    }

    /// What the health message says beyond the level.
    fn note(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.discovered_id.is_none() && self.id_waits > 0 {
            let why = self
                .serial_error
                .as_deref()
                .unwrap_or("no serial number yet");
            parts.push(format!("waiting for the serial number: {why}"));
        }
        if self.slow_cycles > 0 {
            parts.push(format!("slow read cycle: {} s", self.last_took.as_secs()));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    fn backoff(&self) -> Duration {
        let n = self.health.consecutive_errors().min(4);
        (self.poll_interval * 2u32.pow(n)).min(Duration::from_secs(60))
    }

    fn read_serial(&mut self) {
        let answer = match self
            .client
            .read_holding(decode::SERIAL_START, decode::SERIAL_COUNT)
        {
            Ok(r) => decode::decode_serial(&r),
            // Illegal function or address: this inverter has no such registers.
            Err(Error::Exception(1 | 2)) => None,
            // Tried again on the next poll: no other id is safe to announce.
            Err(e) => {
                self.serial_error = Some(e.to_string());
                return;
            }
        };
        self.serial_error = None;
        if answer.is_some() {
            self.serial = answer;
            self.no_serial = 0;
        } else {
            self.no_serial = self.no_serial.saturating_add(1);
        }
    }

    fn read_slow(&mut self) {
        self.read_serial();
        self.slow_retry = false;
        for (block, (start, count)) in [
            (decode::SETTINGS_START, decode::SETTINGS_COUNT),
            (decode::SETTINGS2_START, decode::SETTINGS2_COUNT),
        ]
        .into_iter()
        .enumerate()
        {
            match self.client.read_holding(start, count) {
                Ok(regs) => {
                    self.settings_failures[block] = 0;
                    for (i, v) in regs.iter().enumerate() {
                        self.settings.insert(start + i as u16, *v);
                    }
                }
                Err(e) => {
                    log::debug(&format!("{}: settings block {start}: {e}", self.cfg.name));
                    let n = self.settings_failures[block].saturating_add(1);
                    self.settings_failures[block] = n;
                    if n < SETTINGS_FAILURES {
                        self.slow_retry = true;
                    } else {
                        // Unknown is honest; the old values may no longer be true.
                        self.settings
                            .retain(|r, _| !(start..start + count).contains(r));
                    }
                }
            }
        }
    }

    fn read_flags(&mut self, start: u16) -> Option<u32> {
        let r = self.client.read_holding(start, 2).ok()?;
        Some(decode::flags32(r[0], r[1]))
    }

    /// The id for this run, once the inverter itself has settled it: its serial
    /// number, which makes the HA unique id survive a cable swap, or the slug
    /// when it keeps answering that it has none. It goes only to the local
    /// broker, never to the log.
    fn stable_id(&self) -> Option<String> {
        self.discovered_id
            .clone()
            .or_else(|| self.serial.clone())
            .or_else(|| (self.no_serial >= NO_SERIAL_ANSWERS).then(|| self.cfg.slug.clone()))
    }

    /// False when the id is not known yet. Entities that Home Assistant already
    /// has keep working meanwhile: their topics do not depend on the id.
    fn publish_discovery(&mut self) -> bool {
        let Some(id) = self.stable_id() else {
            self.id_waits = self.id_waits.saturating_add(1);
            if self.id_waits == 1 || self.id_waits.is_multiple_of(60) {
                log::warn(&format!(
                    "{}: the serial number could not be read yet; discovery waits for it, so that entity ids stay the same",
                    self.cfg.name
                ));
            }
            // With no id there may be no entity at all yet, so one that needs
            // none says why. Not at once: one failed read is common.
            if self.id_waits == NO_SERIAL_ANSWERS || self.id_waits.is_multiple_of(60) {
                let (topic, payload) =
                    discovery::waiting_message(&self.cfg.name, &self.cfg.slug, &self.prefix);
                self.sink.publish(&topic, &payload, true);
            }
            return false;
        };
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
        true
    }

    fn publish_health(&mut self, now: Instant, generation: u64) {
        let level = self.health.level(now);
        // Only fresh values are shown as live; a state that is not renewed
        // must not stay on screen as if it were.
        let online = level == Health::Up;
        // sent again on a new generation: a restarted broker may have lost it
        if self.last_availability != Some((generation, online)) {
            self.sink.publish(
                &self.topics.availability,
                if online { "online" } else { "offline" },
                true,
            );
            if self.last_availability.is_some_and(|(_, o)| o != online) {
                log::info(&format!("{}: {}", self.cfg.name, level.as_str()));
            }
            self.last_availability = Some((generation, online));
        }
        let body = health_body(level, self.note().as_deref());
        self.sink.publish(&self.topics.health, &body, false);
    }

    /// Run one command from the queue, unless it is older than
    /// [`MAX_COMMAND_AGE`].
    pub fn handle_queued(&mut self, (key, payload, received): &Command, now: Instant) {
        let age = received.age(now);
        if age > MAX_COMMAND_AGE {
            let why = if age == Duration::MAX {
                "stale, its age is not known (the clock cannot be read)".into()
            } else {
                format!("stale, received {} s ago", age.as_secs())
            };
            refuse_command(&self.cfg.name, key, payload, &why);
            return;
        }
        self.run_command(key, payload, Some(*received + MAX_COMMAND_AGE));
    }

    /// Run one command from `.../set/<key>`. Refusals and failures are logged
    /// and change nothing; a write that went out is logged with old and new.
    pub fn handle_command(&mut self, key: &str, payload: &str) {
        self.run_command(key, payload, None);
    }

    fn run_command(&mut self, key: &str, payload: &str, not_after: Option<Stamp>) {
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
        let result = registers::perform_write_by(
            &mut self.client,
            self.policy,
            &name,
            reg.reg,
            &text,
            "mqtt",
            not_after,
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
                self.settings.remove(&reg.reg);
                self.slow_retry = true;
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
        // The inverter answers, three times, that the serial number is blank.
        let mut replies = first_cycle_replies();
        replies[0] = reply(1, 3, &[0; 12]);
        for _ in 0..2 {
            replies.push(reply(1, 3, &[0; 12]));
            replies.extend(live_replies());
        }
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        for i in 0..3 {
            p.cycle(t0 + Duration::from_secs(5 * i), 0);
        }
        assert_eq!(
            battery_ids(&p),
            ["eg4_inverter_1_battery_voltage".to_string()]
        );
    }

    /// The replies to the reads of a poll with no slow reads due.
    fn live_replies() -> Vec<Vec<u8>> {
        vec![
            reply(1, 3, &inverter_one()),
            reply(1, 3, &[0, 0]),
            reply(1, 3, &[0, 0]),
        ]
    }

    /// Every unique id announced for the battery voltage.
    fn battery_ids(p: &Poller<Mock, Collect>) -> Vec<String> {
        p.sink()
            .0
            .iter()
            .filter(|m| m.0 == "homeassistant/sensor/eg4_inverter_1/battery_voltage/config")
            .map(|m| {
                let j: serde_json::Value = serde_json::from_str(&m.1).unwrap();
                j["unique_id"].as_str().unwrap().to_string()
            })
            .collect()
    }

    fn states(p: &Poller<Mock, Collect>) -> Vec<serde_json::Value> {
        p.sink()
            .0
            .iter()
            .filter(|m| m.0 == "eg4_reader/inverter_1/state")
            .map(|m| serde_json::from_str(&m.1).unwrap())
            .collect()
    }

    fn availability(p: &Poller<Mock, Collect>) -> Vec<&str> {
        p.sink()
            .0
            .iter()
            .filter(|m| m.0 == "eg4_reader/inverter_1/availability" && m.2)
            .map(|m| m.1.as_str())
            .collect()
    }

    #[test]
    fn one_failed_serial_read_at_first_discovery_does_not_change_the_unique_ids() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(5);
        // First run: only the first serial read fails.
        let mut replies = first_cycle_replies();
        replies[0] = vec![];
        replies.push(reply(1, 3, &serial_regs()));
        replies.extend(live_replies());
        let mut first = poller(replies, Policy::default());
        first.cycle(t0, 1);
        assert!(battery_ids(&first).is_empty(), "no id from a failed read");
        assert_eq!(states(&first).len(), 1, "values still go out");
        first.cycle(t1, 1);
        // Second run: every read works.
        let mut second = poller(first_cycle_replies(), Policy::default());
        second.cycle(t0, 1);
        assert_eq!(battery_ids(&first), battery_ids(&second));
        assert_eq!(
            battery_ids(&second),
            ["eg4_test0000000001_battery_voltage".to_string()]
        );
    }

    #[test]
    fn serial_reads_that_keep_failing_never_fall_back_to_another_id() {
        let mut replies = first_cycle_replies();
        replies[0] = vec![];
        for _ in 0..20 {
            replies.push(vec![]);
            replies.extend(live_replies());
        }
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        for i in 0..21 {
            p.cycle(t0 + Duration::from_secs(5 * i), 1);
        }
        assert_eq!(states(&p).len(), 21);
        assert!(battery_ids(&p).is_empty());
    }

    #[test]
    fn values_go_unavailable_soon_after_reads_start_failing() {
        let mut replies = first_cycle_replies();
        replies.extend([vec![], vec![]]); // two failed polls
        replies.extend(live_replies());
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        p.cycle(t0, 0);
        p.cycle(t0 + Duration::from_secs(5), 0);
        assert_eq!(availability(&p), ["online"], "one missed poll is no outage");
        p.cycle(t0 + Duration::from_secs(16), 0);
        assert_eq!(availability(&p), ["online", "offline"]);
        assert_eq!(states(&p).len(), 1, "no old state is sent again");
        p.cycle(t0 + Duration::from_secs(36), 0);
        assert_eq!(availability(&p), ["online", "offline", "online"]);
    }

    #[test]
    fn settings_that_can_no_longer_be_read_turn_unknown() {
        let mut replies = first_cycle_replies();
        // The next slow read and its retry: the first settings block fails.
        for _ in 0..2 {
            replies.push(reply(1, 3, &serial_regs()));
            replies.push(vec![]);
            replies.push(reply(1, 3, &[1; 15]));
            replies.extend(live_replies());
        }
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        p.cycle(t0, 0);
        p.cycle(t0 + Duration::from_secs(600), 0);
        p.cycle(t0 + Duration::from_secs(605), 0);
        let s = states(&p);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0]["cfg_max_charging_voltage"], 56.4);
        assert_eq!(s[1]["cfg_max_charging_voltage"], 56.4, "one miss is kept");
        assert!(s[2].get("cfg_max_charging_voltage").is_none());
        // The block that still reads is not touched.
        assert_eq!(s[2]["cfg_remote_switch"], "Remote turn-on");
    }

    #[test]
    fn settings_lost_in_an_outage_are_read_again_right_after_it() {
        let mut replies = first_cycle_replies();
        // The slow read falls in the outage: nothing answers, two polls long.
        replies.extend(vec![vec![]; 5]);
        replies.extend(recovery_replies(564));
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        for s in [0, 600, 610, 630] {
            p.cycle(t0 + Duration::from_secs(s), 0);
        }
        let s = states(&p);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1]["cfg_max_charging_voltage"], 56.4);
    }

    /// A cycle that ends an outage: live, then the serial number and settings,
    /// then faults and warnings.
    fn recovery_replies(max_charging: u16) -> Vec<Vec<u8>> {
        let mut r = first_cycle_replies();
        let mut settings = vec![0u16; 38];
        settings[24] = max_charging;
        r[1] = reply(1, 3, &settings);
        let live = r.remove(3);
        r.insert(0, live);
        r
    }

    #[test]
    fn settings_that_fail_to_read_after_an_outage_are_unknown_not_old() {
        let mut replies = first_cycle_replies();
        replies.push(vec![]); // one failed live read, settings not due
        let mut failing = recovery_replies(564);
        failing[2] = vec![]; // the first settings block
        replies.extend(failing);
        // The retry on the next poll: serial number and settings come first.
        replies.extend(first_cycle_replies());
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        for s in [0, 5, 10, 15] {
            p.cycle(t0 + Duration::from_secs(s), 0);
        }
        let s = states(&p);
        assert_eq!(s.len(), 3);
        assert!(s[1].get("cfg_max_charging_voltage").is_none());
        assert_eq!(s[2]["cfg_max_charging_voltage"], 56.4);
    }

    fn last_health(p: &Poller<Mock, Collect>) -> serde_json::Value {
        let m = p
            .sink()
            .0
            .iter()
            .rfind(|m| m.0 == "eg4_reader/inverter_1/health")
            .unwrap();
        serde_json::from_str(&m.1).unwrap()
    }

    #[test]
    fn a_refused_serial_read_on_a_new_install_is_explained() {
        let mut refused = vec![1, 0x83, 0x04];
        let crc = crate::crc::crc16(&refused);
        refused.extend_from_slice(&crc.to_le_bytes());
        let mut replies = first_cycle_replies();
        replies[0] = refused.clone();
        for _ in 0..2 {
            replies.push(refused.clone());
            replies.extend(live_replies());
        }
        replies.push(reply(1, 3, &serial_regs()));
        replies.extend(live_replies());
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        for i in 0..3 {
            p.cycle(t0 + Duration::from_secs(5 * i), 1);
        }
        let status = "homeassistant/sensor/eg4_inverter_1/serial_status/config";
        let sent = |p: &Poller<Mock, Collect>| -> Vec<String> {
            p.sink()
                .0
                .iter()
                .filter(|m| m.0 == status)
                .map(|m| m.1.clone())
                .collect()
        };
        let shown: serde_json::Value = serde_json::from_str(&sent(&p)[0]).unwrap();
        assert!(shown.get("device").is_none(), "it must not make a device");
        assert!(battery_ids(&p).is_empty());
        let note = last_health(&p)["note"].as_str().unwrap().to_string();
        assert!(
            note.contains("serial number: modbus exception 0x04"),
            "{note}"
        );
        // Read at last: the real ids, and the stand-in entity is removed.
        p.cycle(t0 + Duration::from_secs(15), 1);
        assert_eq!(battery_ids(&p), ["eg4_test0000000001_battery_voltage"]);
        assert_eq!(sent(&p).last().unwrap(), "");
        assert!(last_health(&p).get("note").is_none());
    }

    #[test]
    fn a_slow_read_cycle_is_said_in_the_health_message() {
        let mut replies = first_cycle_replies();
        replies.extend(live_replies());
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        p.cycle(t0, 0);
        assert!(last_health(&p).get("note").is_none());
        p.slow_after = Duration::ZERO;
        p.cycle(t0 + Duration::from_secs(5), 0);
        let h = last_health(&p);
        assert!(h["note"].as_str().unwrap().starts_with("slow read cycle"));
        assert_eq!(h["health"], "up");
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
        p.handle_queued(&("eq_time".into(), "30".into(), t0.into()), late);
        p.handle_queued(&("remote_switch".into(), "OFF".into(), t0.into()), late);
        assert!(p.client.into_transport().written.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_command_from_before_a_suspend_is_not_run() {
        if crate::clock::boot_time().is_some_and(|t| t <= MAX_COMMAND_AGE) {
            return; // the host started seconds ago
        }
        let policy = Policy {
            allow_writes: true,
            allow_power_control: false,
        };
        let mut p = poller(vec![], policy);
        let cmd = ("eq_time".into(), "30".into(), Stamp::before_suspend());
        p.handle_queued(&cmd, Instant::now());
        assert!(p.client.into_transport().written.is_empty());
    }

    #[test]
    fn a_command_that_ages_out_during_the_reads_is_not_written() {
        let policy = Policy {
            allow_writes: true,
            allow_power_control: false,
        };
        let mut p = poller(vec![reply(1, 3, &[10])], policy);
        // Fresh when taken off the queue, too old by the time of the write.
        let received = Instant::now()
            .checked_sub(MAX_COMMAND_AGE + Duration::from_secs(1))
            .unwrap();
        p.handle_queued(&("eq_time".into(), "30".into(), received.into()), received);
        let written = p.client.into_transport().written;
        assert_eq!(written.len(), 1, "the old value was read, nothing written");
    }

    #[test]
    fn settings_are_read_again_after_an_outage_that_missed_the_slow_read() {
        let mut replies = first_cycle_replies();
        replies.push(vec![]); // one failed live read, settings not due
        replies.extend(recovery_replies(550));
        let mut p = poller(replies, Policy::default());
        let t0 = Instant::now();
        for s in [0, 5, 10] {
            p.cycle(t0 + Duration::from_secs(s), 0);
        }
        let s = states(&p);
        assert_eq!(s.len(), 2);
        // Never the old 56.4, and no spell of unknown either.
        assert_eq!(s[1]["cfg_max_charging_voltage"], 55.0);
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
        p.handle_queued(
            &("eq_time".into(), "30".into(), t0.into()),
            t0 + MAX_COMMAND_AGE,
        );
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

    #[test]
    fn availability_is_sent_again_on_a_new_generation_as_it_is_now() {
        // no replies at all: the inverter is not being read
        let opts = ClientOptions {
            attempts: 1,
            timeout: Duration::from_millis(20),
            ..ClientOptions::default()
        };
        let client = Client::new(Mock::new(Vec::new()), opts);
        let mut p = Poller::new(
            cfg(),
            client,
            Collect::default(),
            Policy::default(),
            "homeassistant",
            Duration::from_secs(10),
            Duration::from_secs(300),
        );
        let topic = p.topics().availability.clone();
        let sent = |p: &Poller<Mock, Collect>| -> Vec<String> {
            p.sink()
                .0
                .iter()
                .filter(|m| m.0 == topic)
                .map(|m| m.1.clone())
                .collect()
        };
        let now = Instant::now();
        p.cycle(now, 1);
        p.cycle(now, 1);
        assert_eq!(sent(&p), ["offline"], "only on a change");
        p.cycle(now, 2);
        assert_eq!(sent(&p), ["offline", "offline"], "and after a reconnect");
    }
}
