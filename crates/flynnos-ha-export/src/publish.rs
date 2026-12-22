//! What is published and when, independent of any MQTT library: an
//! [`Exporter`] writes to a [`Sink`]. Tests use a recording sink; the real
//! one is in [`crate::mqtt`].

use crate::announced::AnnouncedFile;
use crate::assets;
use crate::collect::Collector;
use crate::config::HaExport;
use crate::entities::*;
use crate::events;
use crate::model::{clean_up, up_problems};
use crate::mqtt::{Host, Level};
use crate::update;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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
    /// object id to its discovery topic (kept so it can be removed again)
    /// and whether the sink has taken the config on this connection.
    announced_up: BTreeMap<String, (String, bool)>,
    /// The Up list has held a target since the start. Until then an empty
    /// one is the board not filled yet, and nothing is removed for it.
    up_loaded: bool,
    /// A publish failed and nothing has gone through since (logged once).
    failing: bool,
    /// Up-list problems already logged (each is logged once).
    logged_up: BTreeSet<String>,
    /// The counts the alert event entity compares against (FT-307).
    watch: events::Watch,
    /// Per-asset discovery configs announced (FT-304): topic to payload, so a
    /// changed one is sent again and one that is gone is removed. An empty
    /// payload means "to be sent again".
    announced_assets: BTreeMap<String, String>,
    /// The retained state topics written for those assets: one that is gone
    /// is cleared too, so the last readings do not stay on the broker.
    asset_states: BTreeSet<String>,
    /// Set on every status tick: a newer signed build is known (FT-310). The
    /// Install gate reads it.
    update_available: Option<Arc<AtomicBool>>,
    /// The announced Up and asset topics on disk (FT-1543).
    file: Option<AnnouncedFile>,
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
            up_loaded: false,
            failing: false,
            logged_up: BTreeSet::new(),
            watch: events::Watch::default(),
            announced_assets: BTreeMap::new(),
            asset_states: BTreeSet::new(),
            update_available: None,
            file: None,
        }
    }

    /// Keep the announced topics in `path`, and take over those an earlier
    /// run left there, so that what is gone since is removed. Only topics of
    /// this publisher's own Up and asset entities are taken over.
    pub fn with_state_file(mut self, path: PathBuf) -> Self {
        let file = AnnouncedFile::open(path);
        let config = format!("{}/", self.cfg.discovery_prefix);
        let asset_state = format!("{}/asset/", self.cfg.topic_prefix);
        for t in file.topics() {
            if t.starts_with(&asset_state) && t.ends_with("/state") {
                self.asset_states.insert(t.clone());
                continue;
            }
            let Some(rest) = t.strip_prefix(&config) else {
                continue;
            };
            let parts: Vec<&str> = rest.split('/').collect();
            let [_, node, object, "config"] = parts[..] else {
                continue;
            };
            if node == DEVICE_ID && object.starts_with("up_") {
                self.announced_up
                    .insert(object.to_string(), (t.clone(), false));
            } else if node
                .strip_prefix(DEVICE_ID)
                .is_some_and(|n| n.starts_with('_'))
            {
                self.announced_assets.insert(t.clone(), String::new());
            }
        }
        self.file = Some(file);
        self
    }

    fn save_announced(&mut self) {
        let Some(file) = &mut self.file else {
            return;
        };
        let now = self
            .announced_up
            .values()
            .map(|(t, _)| t)
            .chain(self.announced_assets.keys())
            .chain(&self.asset_states)
            .cloned()
            .collect();
        if let Err(e) = file.save(now) {
            let msg = format!(
                "home assistant export: cannot keep the list of announced topics ({})",
                e.kind()
            );
            self.log(Level::Warn, &msg);
        }
    }

    /// Where the "a newer build is known" flag goes (the Install gate's).
    pub fn with_update_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.update_available = Some(flag);
        self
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
    /// True when the sink took the message.
    fn put(&mut self, topic: &str, payload: &str, retain: bool) -> bool {
        let sent = self.sink.publish(topic, payload, retain);
        if sent {
            self.failing = false;
        } else if !self.failing {
            self.failing = true;
            self.log(
                Level::Warn,
                "home assistant export: a message was not sent (the queue is full or the connection is gone); later ones may be lost too",
            );
        }
        sent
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
        // the broker may have lost everything, so all is sent again; what was
        // announced is remembered, so that what left meanwhile is removed
        for (_, sent) in self.announced_up.values_mut() {
            *sent = false;
        }
        for payload in self.announced_assets.values_mut() {
            payload.clear();
        }
        let specs = static_entities();
        self.announce(&specs);
        self.announce_extras();
        let up = self.collector.up_list();
        self.sync_up_entities(&up);
        self.sync_assets();
        self.save_announced();
        let topic = availability(&self.cfg);
        self.put(&topic, ONLINE, true);
        self.tick_services();
        self.tick_status(now);
    }

    /// The entities that are not rows of the table: the alert event entity
    /// always, and the update entity only with the Install button on (off:
    /// an empty retained config removes one an earlier run announced).
    fn announce_extras(&mut self) {
        let (t, p) = (
            events::discovery_topic(&self.cfg),
            events::discovery_payload(&self.cfg, self.version).to_string(),
        );
        self.put(&t, &p, true);
        let t = update::discovery_topic(&self.cfg);
        let p = if self.cfg.install_unit.is_some() {
            update::discovery_payload(&self.cfg, self.version).to_string()
        } else {
            String::new()
        };
        self.put(&t, &p, true);
    }

    /// Make the announced asset configs match the assets switched on in HA
    /// (FT-304): announce new or changed ones, remove the ones that left.
    /// Returns the cleaned assets, for their state.
    fn sync_assets(&mut self) -> Vec<assets::Clean> {
        let cleaned = assets::clean(&self.collector.assets());
        let mut want = BTreeMap::new();
        for c in &cleaned {
            for (t, p) in assets::discovery(&self.cfg, c, self.version) {
                want.insert(t, p.to_string());
            }
        }
        let loaded = self.collector.assets_loaded();
        let gone: Vec<String> = self
            .announced_assets
            .keys()
            .filter(|t| loaded && !want.contains_key(*t))
            .cloned()
            .collect();
        for t in gone {
            if self.put(&t, "", true) {
                self.announced_assets.remove(&t);
            }
        }
        for (t, p) in want {
            if self.announced_assets.get(&t) != Some(&p) && self.put(&t, &p, true) {
                self.announced_assets.insert(t, p);
            }
        }
        cleaned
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
        self.up_loaded |= !up.is_empty();
        let gone: Vec<(String, String)> = self
            .announced_up
            .iter()
            .filter(|(o, _)| self.up_loaded && !now.contains(o.as_str()))
            .map(|(o, (t, _))| (o.clone(), t.clone()))
            .collect();
        for (object, topic) in gone {
            if self.put(&topic, "", true) {
                self.announced_up.remove(&object);
            }
        }
        for e in specs {
            if self.announced_up.get(&e.object).is_some_and(|(_, s)| *s) {
                continue;
            }
            let payload = discovery_payload(&self.cfg, &e, self.version).to_string();
            let topic = discovery_topic(&self.cfg, &e);
            if self.put(&topic, &payload, true) {
                self.announced_up.insert(e.object, (topic, true));
            }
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
        // the asset devices (FT-304)
        let mut live = BTreeSet::new();
        for c in self.sync_assets() {
            let topic = assets::state_topic(&self.cfg, &c);
            if self.put(&topic, &assets::state_json(&c).to_string(), true) {
                self.asset_states.insert(topic.clone());
            }
            live.insert(topic);
        }
        let gone: Vec<String> = if self.collector.assets_loaded() {
            self.asset_states.difference(&live).cloned().collect()
        } else {
            Vec::new()
        };
        for topic in gone {
            if self.put(&topic, "", true) {
                self.asset_states.remove(&topic);
            }
        }
        self.save_announced();
        // the alert event (FT-307): not retained, so a restart never replays
        // one; only a rise in a count fires
        let needs = snap.sea.map(|c| c.waiting_on_flynn);
        for e in self.watch.observe(needs, up_problems(&snap.up)) {
            let topic = events::topic(&self.cfg);
            self.put(&topic, &e.payload(), false);
        }
        // urgent alerts from Kora (FT-793): already past their per-incident
        // cooldown; the count is how many, never what or where
        let urgent = self.collector.take_urgent();
        if urgent > 0 {
            let e = events::Event {
                kind: events::SOMETHING_DOWN,
                count: urgent,
            };
            let topic = events::topic(&self.cfg);
            self.put(&topic, &e.payload(), false);
        }
        // installed against latest (FT-310)
        if self.cfg.install_unit.is_some() {
            let info = self.collector.update_info();
            let topic = update::state_topic(&self.cfg);
            self.put(&topic, &info.json().to_string(), true);
            if let Some(f) = &self.update_available {
                f.store(info.available(), Ordering::SeqCst);
            }
        }
    }

    /// Remove every entity from Home Assistant (an empty retained payload on
    /// each discovery topic), then say offline. Nothing calls this yet: with
    /// `enabled = false` the service never connects, so the retained topics
    /// stay on the broker until the device is deleted in Home Assistant.
    pub fn retire(&mut self) {
        for e in static_entities() {
            let topic = discovery_topic(&self.cfg, &e);
            self.put(&topic, "", true);
        }
        let topics: Vec<String> = self.announced_up.values().map(|(t, _)| t.clone()).collect();
        for topic in topics {
            self.put(&topic, "", true);
        }
        self.announced_up.clear();
        let topics: Vec<String> = self.announced_assets.keys().cloned().collect();
        for topic in topics {
            self.put(&topic, "", true);
        }
        self.announced_assets.clear();
        let topics: Vec<String> = std::mem::take(&mut self.asset_states).into_iter().collect();
        for topic in topics {
            self.put(&topic, "", true);
        }
        for topic in [
            events::discovery_topic(&self.cfg),
            update::discovery_topic(&self.cfg),
        ] {
            self.put(&topic, "", true);
        }
        if let Some(f) = &self.update_available {
            f.store(false, Ordering::SeqCst);
        }
        self.save_announced();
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
        // the table's entities, plus the alert event entity; the update
        // entity's config is an empty removal while the Install button is off
        let configs: Vec<_> = log
            .iter()
            .filter(|(t, p, _)| t.ends_with("/config") && !p.is_empty())
            .collect();
        assert_eq!(configs.len(), static_entities().len() + 1);
        assert!(configs.iter().all(|(_, p, r)| *r && p.starts_with('{')));
        assert!(
            log.iter().any(|(t, p, r)| t
                == "homeassistant/update/arcade_flynnos/flynnos_update/config"
                && p.is_empty()
                && *r),
            "no Install button: the update entity is removed, not offered"
        );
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
            if !t.ends_with("availability") && !p.is_empty() {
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

    /// The retained removals, except the update entity's (that one is sent on
    /// every connect while the Install button is off; see its own test).
    fn empties(rec: &Rec) -> Vec<String> {
        rec.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, p, r)| p.is_empty() && *r && !t.contains("/update/"))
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
        // the table, the two Up entities and the alert event entity
        assert_eq!(gone.len(), static_entities().len() + 3);
        assert!(gone.iter().any(|t| t.contains("/event/")));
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

    /// Inputs a test can change between ticks.
    #[derive(Default)]
    struct Live {
        sea: Option<SeaCounts>,
        up: Vec<UpEntry>,
        assets: Vec<crate::assets::AssetFacts>,
        assets_unloaded: bool,
        urgent: u32,
    }
    struct LiveInputs(Arc<Mutex<Live>>);
    impl Inputs for LiveInputs {
        fn sea_counts(&self) -> Option<SeaCounts> {
            self.0.lock().unwrap().sea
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
            self.0.lock().unwrap().up.clone()
        }
        fn assets_loaded(&self) -> bool {
            !self.0.lock().unwrap().assets_unloaded
        }
        fn assets(&self) -> Vec<crate::assets::AssetFacts> {
            self.0.lock().unwrap().assets.clone()
        }
        fn take_urgent(&self) -> u32 {
            std::mem::take(&mut self.0.lock().unwrap().urgent)
        }
    }

    fn live(
        cfg: HaExport,
        stamp: &str,
        latest: Option<&str>,
    ) -> (Exporter<Rec>, Rec, Arc<Mutex<Live>>) {
        let state = Arc::new(Mutex::new(Live::default()));
        let rec = Rec::default();
        let c = Collector::with(
            Box::new(NoRunner),
            Paths {
                reboot_required: "/nonexistent/r".into(),
                update_stamp: stamp.into(),
            },
            Box::new(LiveInputs(state.clone())),
            "0.1.0",
        )
        .with_latest_file(latest.map(Into::into));
        (Exporter::new(cfg, rec.clone(), c, "0.1.0"), rec, state)
    }

    fn base() -> HaExport {
        HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            ..HaExport::default()
        }
    }

    fn sea(waiting: u32) -> Option<SeaCounts> {
        Some(SeaCounts {
            waiting_on_flynn: waiting,
            ..SeaCounts::default()
        })
    }

    fn on(rec: &Rec, topic: &str) -> Vec<(String, bool)> {
        rec.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _, _)| t == topic)
            .map(|(_, p, r)| (p.clone(), *r))
            .collect()
    }

    #[test]
    fn an_alert_event_fires_only_on_a_rise_and_is_never_retained() {
        let (mut ex, rec, st) = live(base(), "/nonexistent/s", None);
        st.lock().unwrap().sea = sea(1);
        st.lock().unwrap().up = vec![entry("nas", State::Up)];
        ex.on_connect(0);
        let cfgs = on(&rec, "homeassistant/event/arcade_flynnos/alert/config");
        assert_eq!(cfgs.len(), 1);
        assert!(cfgs[0].1, "the config is retained");
        assert!(
            on(&rec, "flynnos/arcade/event").is_empty(),
            "start-up is quiet"
        );
        st.lock().unwrap().sea = sea(2);
        ex.tick_status(60);
        ex.tick_status(120);
        let ev = on(&rec, "flynnos/arcade/event");
        assert_eq!(ev.len(), 1, "one rise, one event");
        assert!(!ev[0].1, "an event is not retained");
        let v: serde_json::Value = serde_json::from_str(&ev[0].0).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"event_type": "needs_you", "count": 2})
        );
        // a reconnect does not replay it
        ex.on_connect(180);
        assert_eq!(on(&rec, "flynnos/arcade/event").len(), 1);
        // something goes down
        st.lock().unwrap().up = vec![entry("nas", State::Down)];
        ex.tick_status(240);
        let ev = on(&rec, "flynnos/arcade/event");
        assert_eq!(ev.len(), 2);
        assert!(ev[1].0.contains("something_down"));
        assert!(!ev[1].0.contains("nas"), "no target name in an event");
    }

    #[test]
    fn kora_urgent_alerts_fire_something_down_once_each_and_are_not_retained() {
        let (mut ex, rec, st) = live(base(), "/nonexistent/s", None);
        ex.on_connect(0);
        ex.tick_status(60);
        assert!(on(&rec, "flynnos/arcade/event").is_empty());
        st.lock().unwrap().urgent = 2;
        ex.tick_status(120);
        ex.tick_status(180);
        let ev = on(&rec, "flynnos/arcade/event");
        assert_eq!(ev.len(), 1, "taken once");
        assert!(!ev[0].1, "not retained");
        let v: serde_json::Value = serde_json::from_str(&ev[0].0).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"event_type": "something_down", "count": 2})
        );
    }

    #[test]
    fn asset_devices_follow_the_switch_and_change_with_the_asset() {
        use crate::assets::{AssetFacts, MeterFact, MeterValue};
        let (mut ex, rec, st) = live(base(), "/nonexistent/s", None);
        ex.on_connect(0);
        assert!(
            !rec.0
                .lock()
                .unwrap()
                .iter()
                .any(|(t, _, _)| t.contains("_as_")),
            "no asset is on: no asset device"
        );
        let gen_asset = |hours: f64| AssetFacts {
            id: "AS-7".into(),
            name: "Test generator".into(),
            make: None,
            model: None,
            lifecycle: Some("in_service".into()),
            area: Some("Shed".into()),
            meters: vec![MeterFact {
                name: "run-hours".into(),
                unit: Some("h".into()),
                value: MeterValue::Number(hours),
                at: Some(1_700_000_000),
            }],
        };
        st.lock().unwrap().assets = vec![gen_asset(10.0)];
        ex.tick_status(60);
        let life = "homeassistant/sensor/arcade_flynnos_as_7/lifecycle/config";
        let hours = "homeassistant/sensor/arcade_flynnos_as_7/m_run_hours/config";
        assert_eq!(on(&rec, life).len(), 1);
        assert_eq!(on(&rec, hours).len(), 1);
        assert!(on(&rec, life)[0].1, "retained");
        let state = on(&rec, "flynnos/arcade/asset/as_7/state");
        assert_eq!(state.len(), 1);
        assert!(state[0].1);
        assert!(state[0].0.contains("\"m_run_hours\":10.0"));
        // a new reading changes the state, not the config
        st.lock().unwrap().assets = vec![gen_asset(11.0)];
        ex.tick_status(120);
        assert_eq!(on(&rec, hours).len(), 1, "config not resent");
        assert_eq!(on(&rec, "flynnos/arcade/asset/as_7/state").len(), 2);
        // a new area changes the config
        let mut moved = gen_asset(11.0);
        moved.area = Some("Garage".into());
        st.lock().unwrap().assets = vec![moved];
        ex.tick_status(180);
        assert_eq!(on(&rec, hours).len(), 2, "area is in the device card");
        // the switch goes off: every config of it is removed once
        st.lock().unwrap().assets = Vec::new();
        ex.tick_status(240);
        ex.tick_status(300);
        for t in [life, hours] {
            let all = on(&rec, t);
            assert_eq!(all.last().unwrap(), &(String::new(), true), "{t}");
        }
        assert_eq!(
            empties(&rec).iter().filter(|t| t.contains("_as_7")).count(),
            2
        );
        // and its last readings do not stay retained on the broker either
        let state = on(&rec, "flynnos/arcade/asset/as_7/state");
        assert_eq!(state.last().unwrap(), &(String::new(), true));
        assert_eq!(
            state.iter().filter(|(p, _)| p.is_empty()).count(),
            1,
            "cleared once"
        );
        // a reconnect announces what is on again, and retire removes it
        st.lock().unwrap().assets = vec![gen_asset(12.0)];
        ex.on_connect(360);
        ex.retire();
        let n = empties(&rec).iter().filter(|t| t.contains("_as_7")).count();
        assert_eq!(n, 4);
    }

    #[test]
    fn retire_clears_the_retained_asset_state_too() {
        use crate::assets::{AssetFacts, MeterFact, MeterValue};
        let (mut ex, rec, st) = live(base(), "/nonexistent/s", None);
        ex.on_connect(0);
        st.lock().unwrap().assets = vec![AssetFacts {
            id: "AS-7".into(),
            name: "Test generator".into(),
            make: None,
            model: None,
            lifecycle: Some("in_service".into()),
            area: None,
            meters: vec![MeterFact {
                name: "run-hours".into(),
                unit: Some("h".into()),
                value: MeterValue::Number(1.0),
                at: None,
            }],
        }];
        ex.tick_status(60);
        ex.retire();
        let state = on(&rec, "flynnos/arcade/asset/as_7/state");
        assert_eq!(state.last().unwrap(), &(String::new(), true));
    }

    #[test]
    fn the_install_button_exists_only_when_a_unit_is_set() {
        let (mut ex, rec, _) = live(base(), "/nonexistent/s", None);
        ex.on_connect(0);
        ex.tick_status(60);
        assert!(
            on(&rec, "flynnos/arcade/update").is_empty(),
            "no update state"
        );
        assert_eq!(
            on(
                &rec,
                "homeassistant/update/arcade_flynnos/flynnos_update/config"
            ),
            [(String::new(), true)]
        );
    }

    #[test]
    fn the_update_entity_shows_installed_against_latest_and_sets_the_flag() {
        let dir = std::env::temp_dir().join(format!("ha-export-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (installed, latest) = (dir.join("installed"), dir.join("latest"));
        std::fs::write(&installed, "aaaaaaa1111 1700000000\n").unwrap();
        let cfg = HaExport {
            install_unit: Some("flynnos-update.service".into()),
            ..base()
        };
        let flag = Arc::new(AtomicBool::new(true));
        let (ex, rec, _) = live(
            cfg,
            installed.to_str().unwrap(),
            Some(latest.to_str().unwrap()),
        );
        let mut ex = ex.with_update_flag(flag.clone());
        ex.on_connect(0);
        let cfgs = on(
            &rec,
            "homeassistant/update/arcade_flynnos/flynnos_update/config",
        );
        assert_eq!(cfgs.len(), 1);
        assert!(cfgs[0].0.contains("payload_install"), "{}", cfgs[0].0);
        let st = on(&rec, "flynnos/arcade/update");
        assert_eq!(st.len(), 1);
        assert!(st[0].1, "retained");
        let v: serde_json::Value = serde_json::from_str(&st[0].0).unwrap();
        assert_eq!(v["installed_version"], "aaaaaaa");
        assert!(v.get("latest_version").is_none(), "no latest file: unknown");
        assert!(
            !flag.load(Ordering::SeqCst),
            "unknown latest: nothing to install"
        );
        std::fs::write(&latest, "bbbbbbb2222 1700001000\n").unwrap();
        ex.tick_status(60);
        assert!(flag.load(Ordering::SeqCst), "a newer build is known");
        let st = on(&rec, "flynnos/arcade/update");
        let v: serde_json::Value = serde_json::from_str(&st.last().unwrap().0).unwrap();
        assert_eq!(v["latest_version"], "bbbbbbb");
        ex.retire();
        assert!(!flag.load(Ordering::SeqCst), "retired: no install");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Refuses the first publish to a topic containing `0`, takes the rest.
    #[derive(Clone)]
    struct RefuseOnce(Arc<Mutex<Option<&'static str>>>, Rec);
    impl Sink for RefuseOnce {
        fn publish(&mut self, t: &str, p: &str, r: bool) -> bool {
            let mut refuse = self.0.lock().unwrap();
            if refuse.is_some_and(|s| t.contains(s)) {
                *refuse = None;
                return false;
            }
            self.1.publish(t, p, r)
        }
    }

    #[test]
    fn a_refused_config_is_not_counted_as_announced() {
        let rec = Rec::default();
        let sink = RefuseOnce(Arc::new(Mutex::new(Some("/up_eg4/"))), rec.clone());
        let c = Collector::with(
            Box::new(NoRunner),
            Paths {
                reboot_required: "/nonexistent/r".into(),
                update_stamp: "/nonexistent/s".into(),
            },
            Box::new(Up(Arc::new(Mutex::new(vec![entry("eg4", State::Up)])))),
            "0.1.0",
        );
        let cfg = HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            ..HaExport::default()
        };
        let mut ex = Exporter::new(cfg, sink, c, "0.1.0");
        let sent = |rec: &Rec| {
            rec.0
                .lock()
                .unwrap()
                .iter()
                .filter(|(t, _, _)| t.ends_with("/up_eg4/config"))
                .count()
        };
        ex.on_connect(0);
        assert_eq!(sent(&rec), 0, "refused");
        ex.tick_status(60);
        assert_eq!(sent(&rec), 1, "sent again on the next tick");
    }

    fn one_asset() -> crate::assets::AssetFacts {
        crate::assets::AssetFacts {
            id: "AS-7".into(),
            name: "Test generator".into(),
            make: None,
            model: None,
            lifecycle: Some("in_service".into()),
            area: None,
            meters: Vec::new(),
        }
    }

    const LIFE: &str = "homeassistant/sensor/arcade_flynnos_as_7/lifecycle/config";

    #[test]
    fn an_asset_switched_off_while_the_broker_was_away_is_removed_on_connect() {
        let (mut ex, rec, st) = live(base(), "/nonexistent/s", None);
        st.lock().unwrap().assets = vec![one_asset()];
        ex.on_connect(0);
        st.lock().unwrap().assets = Vec::new();
        ex.on_connect(60);
        let gone = empties(&rec);
        assert!(gone.iter().any(|t| t == LIFE), "{gone:?}");
        assert!(gone.iter().any(|t| t == "flynnos/arcade/asset/as_7/state"));
    }

    #[test]
    fn what_left_while_the_service_was_stopped_is_removed_after_a_restart() {
        let file = std::env::temp_dir().join(format!("ha-announced-{}", std::process::id()));
        // a topic that is not this publisher's own must never be cleared
        let other = "homeassistant/sensor/other_app/temp/config";
        std::fs::write(&file, format!("{other}\n")).unwrap();
        let (ex, _, st) = live(base(), "/nonexistent/s", None);
        let mut ex = ex.with_state_file(file.clone());
        st.lock().unwrap().assets = vec![one_asset()];
        st.lock().unwrap().up = vec![entry("nas", State::Up)];
        ex.on_connect(0);
        let (ex, rec, st) = live(base(), "/nonexistent/s", None);
        let mut ex = ex.with_state_file(file.clone());
        st.lock().unwrap().up = vec![entry("eg4", State::Up)];
        ex.on_connect(60);
        let gone = empties(&rec);
        for t in [
            LIFE,
            "flynnos/arcade/asset/as_7/state",
            "homeassistant/sensor/arcade_flynnos/up_nas/config",
        ] {
            assert!(gone.iter().any(|g| g == t), "{t}: {gone:?}");
        }
        assert!(!gone.iter().any(|g| g == other), "{gone:?}");
        let kept = std::fs::read_to_string(&file).unwrap();
        assert!(
            !kept.contains("_as_7") && !kept.contains("up_nas"),
            "{kept}"
        );
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn nothing_is_removed_before_the_first_good_load() {
        let file = std::env::temp_dir().join(format!("ha-unloaded-{}", std::process::id()));
        let nas = "homeassistant/sensor/arcade_flynnos/up_nas/config";
        std::fs::write(&file, format!("{nas}\n")).unwrap();
        let (ex, rec, st) = live(base(), "/nonexistent/s", None);
        let mut ex = ex.with_state_file(file.clone());
        ex.on_connect(0);
        assert!(!empties(&rec).iter().any(|t| t == nas), "board not filled");
        st.lock().unwrap().up = vec![entry("eg4", State::Up)];
        ex.tick_status(60);
        assert!(empties(&rec).iter().any(|t| t == nas));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn an_empty_list_from_a_failed_load_removes_nothing() {
        let (mut ex, rec, st) = live(base(), "/nonexistent/s", None);
        st.lock().unwrap().assets = vec![one_asset()];
        ex.on_connect(0);
        st.lock().unwrap().assets = Vec::new();
        st.lock().unwrap().assets_unloaded = true;
        ex.on_connect(60);
        assert!(!empties(&rec).iter().any(|t| t.contains("as_7")));
        st.lock().unwrap().assets_unloaded = false;
        ex.tick_status(120);
        assert!(empties(&rec).iter().any(|t| t == LIFE));
    }
}
