//! What is published and when, independent of any MQTT library: an
//! [`Exporter`] writes to a [`Sink`]. Tests use a recording sink; the real
//! one is in [`crate::mqtt`].

use crate::collect::Collector;
use crate::config::HaExport;
use crate::entities::*;
use crate::model::clean_up;
use crate::mqtt::{Host, Level};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Where messages go. `false` means "could not queue it".
pub trait Sink: Send {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> bool;
}

pub struct Exporter<S: Sink> {
    cfg: HaExport,
    sink: S,
    collector: Collector,
    version: &'static str,
    host: Option<Arc<dyn Host>>,
    /// Up-list entities whose discovery config has been published:
    /// object id to its discovery topic (kept so it can be removed again).
    announced_up: BTreeMap<String, String>,
    /// A publish failed and nothing has gone through since (logged once).
    failing: bool,
    /// Up-list problems already logged (each is logged once).
    logged_up: BTreeSet<String>,
}

pub const ONLINE: &str = "online";
pub const OFFLINE: &str = "offline";

impl<S: Sink> Exporter<S> {
    pub fn new(cfg: HaExport, sink: S, collector: Collector, version: &'static str) -> Self {
        Exporter {
            cfg,
            sink,
            collector,
            version,
            host: None,
            announced_up: BTreeMap::new(),
            failing: false,
            logged_up: BTreeSet::new(),
        }
    }

    /// Where log lines go (none by default, as in tests).
    pub fn with_host(mut self, host: Arc<dyn Host>) -> Self {
        self.host = Some(host);
        self
    }

    fn log(&self, level: Level, msg: &str) {
        if let Some(h) = &self.host {
            h.log(level, msg);
        }
    }

    /// Publish one message. The first failure after a good run is logged (the
    /// queue was full or the connection is gone); the next success re-arms it.
    fn put(&mut self, topic: &str, payload: &str, retain: bool) {
        if self.sink.publish(topic, payload, retain) {
            self.failing = false;
        } else if !self.failing {
            self.failing = true;
            self.log(
                Level::Warn,
                "home assistant export: a message was not sent (the queue is full or the connection is gone); later ones may be lost too",
            );
        }
    }

    fn announce(&mut self, specs: &[EntitySpec]) {
        for e in specs {
            let payload = discovery_payload(&self.cfg, e, self.version).to_string();
            let topic = discovery_topic(&self.cfg, e);
            self.put(&topic, &payload, true);
        }
    }

    /// Run on every (re)connect: retained discovery configs for every
    /// entity, then `online`, then a first state of both groups.
    pub fn on_connect(&mut self, now: i64) {
        self.announced_up.clear();
        let specs = static_entities();
        self.announce(&specs);
        let up = self.collector.up_list();
        self.sync_up_entities(&up);
        let topic = availability(&self.cfg);
        self.put(&topic, ONLINE, true);
        self.tick_services();
        self.tick_status(now);
    }

    /// Make the announced Up entities match the list: announce new ones, and
    /// remove the ones that left (an empty retained payload on the discovery
    /// topic makes HA delete the entity). Targets that cannot be named safely
    /// are skipped and logged once.
    fn sync_up_entities(&mut self, up: &[crate::model::UpEntry]) {
        for p in clean_up(up).1 {
            let line = p.describe();
            if self.logged_up.insert(line.clone()) {
                self.log(
                    Level::Warn,
                    &format!("home assistant export: {line}; skipped"),
                );
            }
        }
        let specs = up_entities(up);
        let now: BTreeSet<&str> = specs.iter().map(|e| e.object.as_str()).collect();
        let gone: Vec<(String, String)> = self
            .announced_up
            .iter()
            .filter(|(o, _)| !now.contains(o.as_str()))
            .map(|(o, t)| (o.clone(), t.clone()))
            .collect();
        for (object, topic) in gone {
            self.put(&topic, "", true);
            self.announced_up.remove(&object);
        }
        let fresh: Vec<EntitySpec> = specs
            .into_iter()
            .filter(|e| !self.announced_up.contains_key(&e.object))
            .collect();
        self.announce(&fresh);
        for e in fresh {
            let topic = discovery_topic(&self.cfg, &e);
            self.announced_up.insert(e.object, topic);
        }
    }

    /// The 30 s tick.
    pub fn tick_services(&mut self) {
        let snap = self.collector.services();
        let topic = state_topic(&self.cfg, Group::Services);
        self.put(&topic, &services_json(&snap).to_string(), true);
    }

    /// The 60 s tick.
    pub fn tick_status(&mut self, now: i64) {
        let snap = self.collector.status();
        // entities for new Up entries must exist before their first state,
        // and entities of targets that are gone are removed
        self.sync_up_entities(&snap.up);
        let topic = state_topic(&self.cfg, Group::Status);
        self.put(&topic, &status_json(&snap, now).to_string(), true);
    }

    /// The feature is switched off while running: remove every entity from
    /// Home Assistant (an empty retained payload on each discovery topic),
    /// then say offline. A restart with the feature on announces them again.
    pub fn retire(&mut self) {
        for e in static_entities() {
            let topic = discovery_topic(&self.cfg, &e);
            self.put(&topic, "", true);
        }
        let topics: Vec<String> = self.announced_up.values().cloned().collect();
        for topic in topics {
            self.put(&topic, "", true);
        }
        self.announced_up.clear();
        self.goodbye();
    }

    /// A clean stop: say so, so HA does not wait for the last will.
    pub fn goodbye(&mut self) {
        let topic = availability(&self.cfg);
        self.put(&topic, OFFLINE, true);
    }

    #[cfg(test)]
    pub(crate) fn sink(&self) -> &S {
        &self.sink
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::{Inputs, Paths};
    use crate::model::*;
    use crate::mqtt::{Host, Level};
    use recognizer::source::NoRunner;
    use std::sync::{Arc, Mutex};

    #[derive(Default, Clone)]
    struct Rec(Arc<Mutex<Vec<(String, String, bool)>>>);
    impl Sink for Rec {
        fn publish(&mut self, t: &str, p: &str, r: bool) -> bool {
            self.0.lock().unwrap().push((t.into(), p.into(), r));
            true
        }
    }

    struct Up(Arc<Mutex<Vec<UpEntry>>>);
    impl Inputs for Up {
        fn sea_counts(&self) -> Option<SeaCounts> {
            None
        }
        fn apt_pending(&self) -> Option<u32> {
            None
        }
        fn sea_backup_file_epoch(&self) -> Option<i64> {
            None
        }
        fn uptime_s(&self) -> u64 {
            1
        }
        fn up_list(&self) -> Vec<UpEntry> {
            self.0.lock().unwrap().clone()
        }
    }

    fn exporter(up: Arc<Mutex<Vec<UpEntry>>>) -> (Exporter<Rec>, Rec) {
        let cfg = HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            ..HaExport::default()
        };
        let rec = Rec::default();
        let c = Collector::with(
            Box::new(NoRunner),
            Paths {
                reboot_required: "/nonexistent/r".into(),
                update_stamp: "/nonexistent/s".into(),
            },
            Box::new(Up(up)),
            "0.1.0",
        );
        (Exporter::new(cfg, rec.clone(), c, "0.1.0"), rec)
    }

    #[test]
    fn connect_announces_everything_retained_then_online_then_state() {
        let (mut ex, rec) = exporter(Arc::default());
        ex.on_connect(1_700_000_000);
        let log = rec.0.lock().unwrap().clone();
        let configs: Vec<_> = log
            .iter()
            .filter(|(t, _, _)| t.ends_with("/config"))
            .collect();
        assert_eq!(configs.len(), static_entities().len());
        assert!(configs.iter().all(|(_, p, r)| *r && p.starts_with('{')));
        // order: all configs, then availability, then the two states
        let pos = |t: &str| log.iter().position(|(x, _, _)| x == t).unwrap();
        let last_cfg = log
            .iter()
            .rposition(|(t, _, _)| t.ends_with("/config"))
            .unwrap();
        assert!(last_cfg < pos("flynnos/arcade/availability"));
        assert!(pos("flynnos/arcade/availability") < pos("flynnos/arcade/services"));
        assert!(pos("flynnos/arcade/availability") < pos("flynnos/arcade/state"));
        assert_eq!(log[pos("flynnos/arcade/availability")].1, "online");
        // every payload is valid JSON apart from the availability word
        for (t, p, _) in &log {
            if !t.ends_with("availability") {
                serde_json::from_str::<serde_json::Value>(p).unwrap();
            }
        }
    }

    #[test]
    fn nothing_is_ever_published_to_a_command_topic_and_no_subscription_exists() {
        let (mut ex, rec) = exporter(Arc::default());
        ex.on_connect(0);
        ex.tick_status(60);
        ex.tick_services();
        ex.goodbye();
        for (t, _, _) in rec.0.lock().unwrap().iter() {
            assert!(!t.contains("/set") && !t.contains("command"), "{t}");
        }
        // the Sink trait has no subscribe at all: read-only by construction
    }

    #[test]
    fn up_entries_are_announced_once_when_they_appear() {
        let up = Arc::new(Mutex::new(Vec::new()));
        let (mut ex, rec) = exporter(up.clone());
        ex.on_connect(0);
        let n = |rec: &Rec| {
            rec.0
                .lock()
                .unwrap()
                .iter()
                .filter(|(t, _, _)| t.contains("/up_"))
                .count()
        };
        assert_eq!(n(&rec), 0, "no Up list yet");
        up.lock().unwrap().push(UpEntry {
            id: "eg4".into(),
            name: "EG4".into(),
            state: State::Up,
            last_seen: Some(5),
        });
        ex.tick_status(60);
        assert_eq!(n(&rec), 2, "two configs: state and last seen");
        ex.tick_status(120);
        assert_eq!(n(&rec), 2, "not announced again");
        let state = rec
            .0
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(t, _, _)| t == "flynnos/arcade/state")
            .unwrap()
            .1
            .clone();
        let v: serde_json::Value = serde_json::from_str(&state).unwrap();
        assert_eq!(v["up_eg4"], "up");
        // a reconnect announces it again with everything else
        ex.on_connect(180);
        assert_eq!(n(&rec), 4, "configs go out once more after a reconnect");
        let _ = ex.sink();
    }

    #[test]
    fn goodbye_says_offline_retained() {
        let (mut ex, rec) = exporter(Arc::default());
        ex.goodbye();
        assert_eq!(
            rec.0.lock().unwrap().last().unwrap(),
            &(
                "flynnos/arcade/availability".to_string(),
                "offline".to_string(),
                true
            )
        );
    }

    #[derive(Default)]
    struct Logs(Mutex<Vec<(Level, String)>>);
    impl Host for Logs {
        fn sleep(&self, _: std::time::Duration) -> bool {
            true
        }
        fn log(&self, level: Level, msg: &str) {
            self.0.lock().unwrap().push((level, msg.into()));
        }
    }

    fn entry(id: &str, state: State) -> UpEntry {
        UpEntry {
            id: id.into(),
            name: id.into(),
            state,
            last_seen: None,
        }
    }

    fn empties(rec: &Rec) -> Vec<String> {
        rec.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p, r)| p.is_empty() && *r)
            .map(|(t, _, _)| t.clone())
            .collect()
    }

    #[test]
    fn a_target_that_leaves_is_removed_from_ha() {
        let up = Arc::new(Mutex::new(vec![
            entry("eg4", State::Up),
            entry("nas", State::Down),
        ]));
        let (mut ex, rec) = exporter(up.clone());
        ex.on_connect(0);
        assert!(empties(&rec).is_empty());
        up.lock().unwrap().remove(1);
        ex.tick_status(60);
        assert_eq!(
            empties(&rec),
            [
                "homeassistant/sensor/arcade_flynnos/up_nas/config",
                "homeassistant/sensor/arcade_flynnos/up_nas_seen/config"
            ]
        );
        ex.tick_status(120);
        assert_eq!(empties(&rec).len(), 2, "removed once, not every tick");
        // and it comes back as a normal announcement if the target returns
        up.lock().unwrap().push(entry("nas", State::Up));
        ex.tick_status(180);
        let n = rec
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, p, _)| t.contains("/up_nas/") && !p.is_empty())
            .count();
        assert_eq!(n, 2, "announced on connect, then again on return");
    }

    #[test]
    fn switching_the_feature_off_removes_every_entity() {
        let up = Arc::new(Mutex::new(vec![entry("eg4", State::Up)]));
        let (mut ex, rec) = exporter(up);
        ex.on_connect(0);
        ex.retire();
        let gone = empties(&rec);
        assert_eq!(gone.len(), static_entities().len() + 2);
        assert!(gone.iter().all(|t| t.ends_with("/config")));
        assert!(gone.iter().any(|t| t.contains("/up_eg4/")));
        let last = rec.0.lock().unwrap().last().unwrap().clone();
        assert_eq!(
            last,
            ("flynnos/arcade/availability".into(), "offline".into(), true)
        );
    }

    #[test]
    fn hostile_ids_are_skipped_and_logged_once() {
        let up = Arc::new(Mutex::new(vec![
            entry("+", State::Up),
            entry("a/b", State::Up),
            entry("a}}{{x", State::Up),
            entry("a\"b", State::Up),
        ]));
        let logs = Arc::new(Logs::default());
        let (ex, rec) = exporter(up);
        let mut ex = ex.with_host(logs.clone());
        ex.on_connect(0);
        ex.tick_status(60);
        ex.tick_status(120);
        let topics: Vec<String> = rec
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(t, _, _)| t.clone())
            .collect();
        for t in &topics {
            assert!(
                !t.contains('+') && !t.contains('#') && !t.contains('"') && !t.contains('}'),
                "{t}"
            );
        }
        assert!(topics.iter().any(|t| t.ends_with("/up_a_b/config")));
        assert!(topics.iter().any(|t| t.ends_with("/up_a_x/config")));
        let logs = logs.0.lock().unwrap();
        assert_eq!(
            logs.len(),
            2,
            "one empty id, one duplicate: each once, {logs:?}"
        );
    }

    struct Full(Arc<Mutex<(bool, u32)>>);
    impl Sink for Full {
        fn publish(&mut self, _: &str, _: &str, _: bool) -> bool {
            let mut g = self.0.lock().unwrap();
            g.1 += 1;
            g.0
        }
    }

    #[test]
    fn a_lost_message_is_logged_once_until_sending_works_again() {
        let ok = Arc::new(Mutex::new((false, 0)));
        let logs = Arc::new(Logs::default());
        let c = Collector::with(
            Box::new(NoRunner),
            Paths {
                reboot_required: "/nonexistent/r".into(),
                update_stamp: "/nonexistent/s".into(),
            },
            Box::new(Up(Arc::default())),
            "0.1.0",
        );
        let cfg = HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            ..HaExport::default()
        };
        let mut ex = Exporter::new(cfg, Full(ok.clone()), c, "0.1.0").with_host(logs.clone());
        ex.on_connect(0);
        assert!(ok.lock().unwrap().1 > 10, "many publishes failed");
        assert_eq!(logs.0.lock().unwrap().len(), 1, "but one log line");
        assert_eq!(logs.0.lock().unwrap()[0].0, Level::Warn);
        ok.lock().unwrap().0 = true;
        ex.tick_services();
        ok.lock().unwrap().0 = false;
        ex.tick_services();
        assert_eq!(logs.0.lock().unwrap().len(), 2, "a new outage logs again");
    }
}
