//! What is published and when, independent of any MQTT library: an
//! [`Exporter`] writes to a [`Sink`]. Tests use a recording sink; the real
//! one is in [`crate::mqtt`].

use crate::collect::Collector;
use crate::config::HaExport;
use crate::entities::*;
use std::collections::BTreeSet;

/// Where messages go. `false` means "could not queue it".
pub trait Sink: Send {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> bool;
}

pub struct Exporter<S: Sink> {
    cfg: HaExport,
    sink: S,
    collector: Collector,
    version: &'static str,
    /// Up-list entities whose discovery config has been published.
    announced_up: BTreeSet<String>,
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
            announced_up: BTreeSet::new(),
        }
    }

    fn announce(&mut self, specs: &[EntitySpec]) {
        for e in specs {
            let payload = discovery_payload(&self.cfg, e, self.version).to_string();
            self.sink
                .publish(&discovery_topic(&self.cfg, e), &payload, true);
        }
    }

    /// Run on every (re)connect: retained discovery configs for every
    /// entity, then `online`, then a first state of both groups.
    pub fn on_connect(&mut self, now: i64) {
        self.announced_up.clear();
        let specs = static_entities();
        self.announce(&specs);
        self.sync_up_entities();
        self.sink.publish(&availability(&self.cfg), ONLINE, true);
        self.tick_services();
        self.tick_status(now);
    }

    /// Announce Up-list entities that appeared since last time.
    fn sync_up_entities(&mut self) {
        let up = self.collector.up_list();
        let fresh: Vec<EntitySpec> = up_entities(&up)
            .into_iter()
            .filter(|e| !self.announced_up.contains(&e.object))
            .collect();
        self.announce(&fresh);
        self.announced_up
            .extend(fresh.into_iter().map(|e| e.object));
    }

    /// The 30 s tick.
    pub fn tick_services(&mut self) {
        let snap = self.collector.services();
        self.sink.publish(
            &state_topic(&self.cfg, Group::Services),
            &services_json(&snap).to_string(),
            true,
        );
    }

    /// The 60 s tick.
    pub fn tick_status(&mut self, now: i64) {
        let snap = self.collector.status();
        // entities for new Up entries must exist before their first state
        let specs = up_entities(&snap.up);
        let fresh: Vec<EntitySpec> = specs
            .into_iter()
            .filter(|e| !self.announced_up.contains(&e.object))
            .collect();
        self.announce(&fresh);
        self.announced_up
            .extend(fresh.into_iter().map(|e| e.object));
        self.sink.publish(
            &state_topic(&self.cfg, Group::Status),
            &status_json(&snap, now).to_string(),
            true,
        );
    }

    /// A clean stop: say so, so HA does not wait for the last will.
    pub fn goodbye(&mut self) {
        self.sink.publish(&availability(&self.cfg), OFFLINE, true);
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
            status: UpStatus::Up,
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
}
