//! Home Assistant MQTT discovery and the state topics. Pure: it only calls a
//! [`Sink`], so tests read back what would have been sent.
//!
//! HA devices (one MQTT device each):
//! - `FlynnOS eero reader`: reader status (ok / login_required / cloud_error), last good poll;
//! - `Network`: WAN status, last speed test, total clients, the topology sensor;
//! - one per eero node: status, clients, backhaul, mesh quality, firmware;
//! - one device_tracker per client (all, or only the named ones).
//!
//! Topics: `flynnos/eero/...` (states, attributes, availability) and the
//! retained graph on the configured topology topic (`flynnos/network/topology`).

use crate::config::ClientMode;
use crate::log;
use crate::model::{Client, Network, Node};
use crate::topology;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

/// `online` only while the network values come from a recent good read.
pub const STATUS_TOPIC: &str = "flynnos/eero/status";
/// The reader process itself: the broker's last will sets it `offline`.
pub const READER_TOPIC: &str = "flynnos/eero/reader/availability";
const READER_STATE: &str = "flynnos/eero/reader/state";
const TOPOLOGY_STATE: &str = "flynnos/eero/topology/state";
const TOPOLOGY_ATTRS: &str = "flynnos/eero/topology/attributes";

pub trait Sink {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool);
    /// Messages that could never be sent.
    fn dropped(&self) -> u64 {
        0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderState {
    Ok,
    LoginRequired,
    CloudError,
}

impl ReaderState {
    pub fn as_str(self) -> &'static str {
        match self {
            ReaderState::Ok => "ok",
            ReaderState::LoginRequired => "login_required",
            ReaderState::CloudError => "cloud_error",
        }
    }
}

/// `2026-12-07T10:00:00Z` from seconds since the epoch (std only).
pub fn iso_utc(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    // civil-from-days, Howard Hinnant's algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// Does the filter want a tracker for this client?
pub fn wanted(mode: &ClientMode, c: &Client) -> bool {
    match mode {
        ClientMode::All => true,
        ClientMode::Named(names) => names.iter().any(|n| {
            let n = n.to_ascii_lowercase();
            let id = crate::model::mac_id(&n);
            [&c.nickname, &c.display_name, &c.hostname]
                .into_iter()
                .flatten()
                .any(|x| x.to_ascii_lowercase() == n)
                || (id.len() == 12 && id == c.mac_id())
        }),
    }
}

pub struct Publisher<S: Sink> {
    sink: S,
    prefix: String,
    topology_topic: String,
    topology_max_bytes: usize,
    mode: ClientMode,
    /// Discovery topic to the config text last sent for it.
    announced: BTreeMap<String, String>,
    /// Latency has never been seen in eero's reply; once it is, keep its entity.
    latency_seen: bool,
    generation: u64,
    reader_generation: Option<u64>,
    /// A reply with both lists has been read since the start.
    full_seen: bool,
    /// The announced discovery topics on disk, and what it holds (FT-1543).
    state_file: Option<PathBuf>,
    saved: String,
}

fn device_for(identifier: &str, name: &str, model: &str) -> Value {
    json!({"identifiers": [identifier], "name": name, "manufacturer": "eero", "model": model})
}

impl<S: Sink> Publisher<S> {
    pub fn new(
        sink: S,
        prefix: &str,
        topology_topic: &str,
        topology_max_bytes: usize,
        mode: ClientMode,
    ) -> Self {
        Publisher {
            sink,
            prefix: prefix.to_string(),
            topology_topic: topology_topic.to_string(),
            topology_max_bytes,
            mode,
            announced: BTreeMap::new(),
            latency_seen: false,
            generation: 0,
            reader_generation: None,
            full_seen: false,
            state_file: None,
            saved: String::new(),
        }
    }

    /// Keep the announced discovery topics in `path`, and take over those an
    /// earlier run left there, so that what is gone since is removed. Only
    /// this reader's own config topics are taken over.
    pub fn with_state_file(mut self, path: PathBuf) -> Self {
        self.saved = std::fs::read_to_string(&path).unwrap_or_default();
        let prefix = format!("{}/", self.prefix);
        for t in self.saved.lines() {
            if t.starts_with(&prefix) && t.contains("/flynnos_eero/") && t.ends_with("/config") {
                self.latency_seen |= t.contains("_speed_latency/");
                self.announced.insert(t.to_string(), String::new());
            }
        }
        self.state_file = Some(path);
        self
    }

    /// Write the list when it changed: topics only, mode 0600, renamed over
    /// the old file so a cut-off save keeps it.
    fn save_announced(&mut self) {
        let Some(path) = &self.state_file else {
            return;
        };
        let now: String = self.announced.keys().map(|t| format!("{t}\n")).collect();
        if now == self.saved {
            return;
        }
        let tmp = path.with_extension("tmp");
        let write = || -> std::io::Result<()> {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create(true).truncate(true);
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let mut f = o.open(&tmp)?;
            f.write_all(now.as_bytes())?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        };
        match write() {
            Ok(()) => self.saved = now,
            Err(e) => log::warn(&format!(
                "cannot keep the list of announced topics ({})",
                e.kind()
            )),
        }
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    fn config_topic(&self, component: &str, key: &str) -> String {
        format!("{}/{component}/flynnos_eero/{key}/config", self.prefix)
    }

    /// One discovery entity: `(topic, config)`.
    #[allow(clippy::too_many_arguments)]
    fn entity(
        &self,
        component: &str,
        key: &str,
        name: &str,
        state_topic: &str,
        template: &str,
        device: &Value,
        extra: Value,
    ) -> (String, Value) {
        let mut m = Map::new();
        m.insert("name".into(), json!(name));
        m.insert("unique_id".into(), json!(format!("flynnos_eero_{key}")));
        m.insert("has_entity_name".into(), json!(true));
        m.insert("state_topic".into(), json!(state_topic));
        if !template.is_empty() {
            m.insert("value_template".into(), json!(template));
        }
        m.insert(
            "availability".into(),
            json!([{"topic": STATUS_TOPIC}, {"topic": READER_TOPIC}]),
        );
        m.insert("availability_mode".into(), json!("all"));
        m.insert("device".into(), device.clone());
        m.insert("origin".into(), json!({"name": "flynnos-eero-reader"}));
        if let Value::Object(x) = extra {
            m.extend(x);
        }
        (self.config_topic(component, key), Value::Object(m))
    }

    /// Send configs that are new, changed or (after a reconnect / HA restart)
    /// all of them; remove the ones that are gone. `stays` says which of
    /// those that are not wanted may not be removed on this reply.
    fn sync(
        &mut self,
        wanted: Vec<(String, Value)>,
        generation: u64,
        stays: impl Fn(&str) -> bool,
    ) {
        let resend = generation != self.generation;
        self.generation = generation;
        let mut keep = BTreeMap::new();
        for (topic, cfg) in wanted {
            let text = cfg.to_string();
            if resend || self.announced.get(&topic) != Some(&text) {
                self.sink.publish(&topic, &text, true);
            }
            keep.insert(topic, text);
        }
        let gone: Vec<String> = self
            .announced
            .keys()
            .filter(|t| !keep.contains_key(*t) && !t.contains("/reader_") && !stays(t))
            .cloned()
            .collect();
        for t in gone {
            self.sink.publish(&t, "", true);
            // a removed tracker's retained state and attributes (MAC, IP,
            // name) would otherwise stay on the broker for good
            if let Some(id) = t
                .split('/')
                .find_map(|part| part.strip_prefix("client_"))
                .filter(|_| t.contains("/device_tracker/"))
            {
                self.sink
                    .publish(&format!("flynnos/eero/client/{id}/state"), "", true);
                self.sink
                    .publish(&format!("flynnos/eero/client/{id}/attributes"), "", true);
            }
            self.announced.remove(&t);
        }
        if resend {
            // kept but not sent again: send it when it is next wanted
            for (t, c) in &mut self.announced {
                if !keep.contains_key(t) && !t.contains("/reader_") {
                    c.clear();
                }
            }
        }
        for (t, c) in keep {
            self.announced.insert(t, c);
        }
        self.save_announced();
    }

    fn reader_entities(&self) -> Vec<(String, Value)> {
        let dev = device_for("flynnos_eero_reader", "FlynnOS eero reader", "eero-reader");
        let mut entities = vec![
            self.entity(
                "sensor",
                "reader_status",
                "Reader status",
                READER_STATE,
                "{{ value_json.status }}",
                &dev,
                json!({"icon": "mdi:router-network", "entity_category": "diagnostic"}),
            ),
            self.entity(
                "sensor",
                "reader_last_poll",
                "Last good poll",
                READER_STATE,
                "{{ value_json.last_poll }}",
                &dev,
                json!({"device_class": "timestamp", "entity_category": "diagnostic"}),
            ),
        ];
        // the reader's own entities stay available while the data is stale
        for (_, c) in &mut entities {
            if let Some(m) = c.as_object_mut() {
                m.remove("availability");
                m.remove("availability_mode");
                m.insert("availability_topic".into(), json!(READER_TOPIC));
            }
        }
        entities
    }

    /// Availability, reader entities and the reader state. Call on connect
    /// and after every poll, after `publish_network` so new values arrive
    /// before they are marked available. `fresh` says whether the network
    /// values may be shown; `last_poll` is the last good poll time.
    pub fn publish_reader(
        &mut self,
        state: ReaderState,
        last_poll: Option<&str>,
        fresh: bool,
        generation: u64,
    ) {
        // nothing runs on a stop, crash or power cut, so the data topic can
        // still be retained `online`: take it offline before the reader is
        // online again, or old values would show as live for a moment
        if fresh {
            self.sink.publish(READER_TOPIC, "online", true);
            self.sink.publish(STATUS_TOPIC, "online", true);
        } else {
            self.sink.publish(STATUS_TOPIC, "offline", true);
            self.sink.publish(READER_TOPIC, "online", true);
        }
        if self.reader_generation != Some(generation) {
            for (t, c) in self.reader_entities() {
                self.sink.publish(&t, &c.to_string(), true);
                self.announced.insert(t, c.to_string());
            }
            self.reader_generation = Some(generation);
            self.save_announced();
        }
        let mut m = json!({"status": state.as_str()});
        if let Some(p) = last_poll {
            m["last_poll"] = json!(p);
        }
        self.sink.publish(READER_STATE, &m.to_string(), true);
    }

    fn network_entities(&self, net: &Network) -> Vec<(String, Value)> {
        let nk = format!("net{}", net.id);
        let st = format!("flynnos/eero/network/{}/state", net.id);
        let dev = device_for(
            &format!("flynnos_eero_{nk}"),
            "eero Network",
            "eero network",
        );
        let e = |comp: &str, k: &str, name: &str, tpl: &str, extra: Value| {
            self.entity(comp, &format!("{nk}_{k}"), name, &st, tpl, &dev, extra)
        };
        let mut v = vec![
            e(
                "sensor",
                "wan_status",
                "WAN status",
                "{{ value_json.wan_status }}",
                json!({"icon": "mdi:wan"}),
            ),
            e(
                "binary_sensor",
                "wan_up",
                "WAN up",
                // "None" is how Home Assistant is told "unknown"
                "{{ 'None' if value_json.wan_up is none else ('ON' if value_json.wan_up else 'OFF') }}",
                json!({"device_class": "connectivity"}),
            ),
            e(
                "sensor",
                "mesh_status",
                "Mesh status",
                "{{ value_json.mesh_status }}",
                json!({"icon": "mdi:access-point-network"}),
            ),
            e(
                "sensor",
                "clients",
                "Clients",
                "{{ value_json.clients }}",
                json!({"state_class": "measurement", "icon": "mdi:devices"}),
            ),
            e(
                "sensor",
                "speed_down",
                "Speed test download",
                "{{ value_json.speed_down_mbps }}",
                json!({"device_class": "data_rate", "unit_of_measurement": "Mbit/s", "state_class": "measurement"}),
            ),
            e(
                "sensor",
                "speed_up",
                "Speed test upload",
                "{{ value_json.speed_up_mbps }}",
                json!({"device_class": "data_rate", "unit_of_measurement": "Mbit/s", "state_class": "measurement"}),
            ),
            e(
                "sensor",
                "speed_date",
                "Speed test time",
                "{{ value_json.speed_date }}",
                json!({"device_class": "timestamp"}),
            ),
        ];
        if self.latency_seen {
            v.push(e(
                "sensor",
                "speed_latency",
                "Speed test latency",
                "{{ value_json.speed_latency_ms }}",
                json!({"unit_of_measurement": "ms", "state_class": "measurement", "icon": "mdi:timer-outline"}),
            ));
        }
        v.push(self.entity(
            "sensor",
            &format!("{nk}_topology"),
            "Topology",
            TOPOLOGY_STATE,
            "",
            &dev,
            json!({
                "json_attributes_topic": TOPOLOGY_ATTRS,
                "icon": "mdi:graph-outline",
                "unit_of_measurement": "clients",
            }),
        ));
        v
    }

    fn node_entities(&self, net: &Network, n: &Node) -> Vec<(String, Value)> {
        let nk = format!("net{}_node{}", net.id, n.id);
        let st = format!("flynnos/eero/node/{}/{}/state", net.id, n.id);
        let mut dev = device_for(
            &format!("flynnos_eero_{nk}"),
            &format!("eero {}", n.location),
            &n.model,
        );
        dev["via_device"] = json!(format!("flynnos_eero_net{}", net.id));
        if let Some(fw) = &n.firmware {
            dev["sw_version"] = json!(fw);
        }
        let e = |comp: &str, k: &str, name: &str, tpl: &str, extra: Value| {
            self.entity(comp, &format!("{nk}_{k}"), name, &st, tpl, &dev, extra)
        };
        vec![
            {
                let mut x = e(
                    "sensor",
                    "status",
                    "Status",
                    "{{ value_json.status }}",
                    json!({"icon": "mdi:router-wireless"}),
                );
                x.1["json_attributes_topic"] = json!(st);
                x
            },
            e(
                "sensor",
                "clients",
                "Clients",
                "{{ value_json.clients }}",
                json!({"state_class": "measurement", "icon": "mdi:devices"}),
            ),
            e(
                "sensor",
                "backhaul",
                "Backhaul",
                "{{ value_json.backhaul }}",
                json!({"icon": "mdi:lan-connect"}),
            ),
            e(
                "sensor",
                "mesh_quality",
                "Mesh quality",
                "{{ value_json.mesh_bars }}",
                json!({"state_class": "measurement", "unit_of_measurement": "bars", "icon": "mdi:signal"}),
            ),
            e(
                "sensor",
                "firmware",
                "Firmware",
                "{{ value_json.firmware }}",
                json!({"entity_category": "diagnostic"}),
            ),
        ]
    }

    fn client_entity(&self, c: &Client) -> (String, Value) {
        let id = c.mac_id();
        let mut dev = json!({"connections": [["mac", c.mac]], "name": c.name()});
        if let Some(m) = &c.maker {
            dev["manufacturer"] = json!(m);
        }
        let mut e = self.entity(
            "device_tracker",
            &format!("client_{id}"),
            &c.name(),
            &format!("flynnos/eero/client/{id}/state"),
            "",
            &dev,
            json!({
                "source_type": "router",
                "payload_home": "home",
                "payload_not_home": "not_home",
                "json_attributes_topic": format!("flynnos/eero/client/{id}/attributes"),
            }),
        );
        // The tracker is the device's main entity: `name: null` makes HA use
        // the device name, instead of warning that the entity name repeats it.
        e.1["name"] = Value::Null;
        e
    }

    /// Everything one poll produces. `generation` changes when the broker
    /// reconnects or Home Assistant announces it restarted: then every
    /// discovery config is sent again.
    pub fn publish_network(&mut self, net: &Network, updated: &str, generation: u64) {
        if net.speed.as_ref().is_some_and(|s| s.latency_ms.is_some()) {
            self.latency_seen = true;
        }
        let tracked: Vec<&Client> = net
            .clients
            .iter()
            .filter(|c| wanted(&self.mode, c))
            .collect();

        let mut ents = self.network_entities(net);
        for n in &net.nodes {
            ents.extend(self.node_entities(net, n));
        }
        for c in &tracked {
            ents.push(self.client_entity(c));
        }
        let (has_nodes, has_clients) = (net.has_nodes, net.has_clients);
        self.full_seen |= has_nodes && has_clients;
        let full_seen = self.full_seen;
        self.sync(ents, generation, |t| {
            !full_seen
                || (!has_clients && t.contains("/device_tracker/"))
                || (!has_nodes && t.contains("_node"))
        });
        self.publish_unknown(net);

        // states
        let sp = net.speed.as_ref();
        let state = json!({
            "wan_status": net.internet_status,
            "wan_up": net.isp_up,
            "mesh_status": net.mesh_status,
            "clients": net.has_clients.then_some(net.clients_count),
            "speed_down_mbps": sp.and_then(|s| s.down_mbps),
            "speed_up_mbps": sp.and_then(|s| s.up_mbps),
            "speed_latency_ms": sp.and_then(|s| s.latency_ms),
            "speed_date": sp.and_then(|s| s.date.clone()),
        });
        self.sink.publish(
            &format!("flynnos/eero/network/{}/state", net.id),
            &state.to_string(),
            true,
        );
        for n in &net.nodes {
            let nodestate = json!({
                "status": n.status,
                "clients": n.clients,
                "backhaul": n.backhaul,
                "mesh_bars": n.mesh_bars,
                "firmware": n.firmware,
                "model": n.model,
                "location": n.location,
                "gateway": n.gateway,
                "update_available": n.update_available,
            });
            self.sink.publish(
                &format!("flynnos/eero/node/{}/{}/state", net.id, n.id),
                &nodestate.to_string(),
                true,
            );
        }
        for c in &tracked {
            let id = c.mac_id();
            // "None" resets the tracker to unknown
            let home = match c.connected {
                Some(true) => "home",
                Some(false) => "not_home",
                None => "None",
            };
            self.sink
                .publish(&format!("flynnos/eero/client/{id}/state"), home, true);
            self.sink.publish(
                &format!("flynnos/eero/client/{id}/attributes"),
                &client_attributes(c, &net.nodes).to_string(),
                true,
            );
        }

        // the graph, from both lists only
        if !(net.has_nodes && net.has_clients) {
            self.sink.publish(TOPOLOGY_STATE, "None", true);
            return;
        }
        let graph = topology::build(net, updated);
        let (full, _) = topology::fit(graph.clone(), self.topology_max_bytes);
        self.sink.publish(&self.topology_topic.clone(), &full, true);
        let (small, _) = topology::fit(graph, topology::SENSOR_MAX_BYTES);
        self.sink.publish(TOPOLOGY_ATTRS, &small, true);
        self.sink
            .publish(TOPOLOGY_STATE, &net.clients_count.to_string(), true);
    }

    /// The nodes and trackers of a list that is missing from this reply are
    /// kept, and their retained states say unknown, not the old values.
    fn publish_unknown(&mut self, net: &Network) {
        for topic in self.announced.keys() {
            if !net.has_clients
                && topic.contains("/device_tracker/")
                && let Some(id) = topic.split('/').find_map(|p| p.strip_prefix("client_"))
            {
                self.sink
                    .publish(&format!("flynnos/eero/client/{id}/state"), "None", true);
            }
            let node = topic
                .split('/')
                .find_map(|p| p.strip_prefix("net")?.strip_suffix("_status"))
                .and_then(|p| p.split_once("_node"));
            if !net.has_nodes
                && let Some((n, id)) = node
            {
                let unknown = json!({
                    "status": null, "clients": null, "backhaul": null,
                    "mesh_bars": null, "firmware": null,
                });
                self.sink.publish(
                    &format!("flynnos/eero/node/{n}/{id}/state"),
                    &unknown.to_string(),
                    true,
                );
            }
        }
    }

    /// Clean shutdown: say offline (the broker's last will covers a crash).
    pub fn goodbye(&mut self) {
        self.sink.publish(STATUS_TOPIC, "offline", true);
        self.sink.publish(READER_TOPIC, "offline", true);
    }
}

pub fn client_attributes(c: &Client, nodes: &[Node]) -> Value {
    let node = topology::client_node(c, nodes);
    let mut m = Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            m.insert(k.into(), v);
        }
    };
    put("name", Some(json!(c.name())));
    put("mac", Some(json!(c.mac)));
    put("ip", c.ip.as_ref().map(|x| json!(x)));
    put("maker", c.maker.as_ref().map(|x| json!(x)));
    put("device_type", c.device_type.as_ref().map(|x| json!(x)));
    put(
        "node",
        node.map(|n| json!(n.location))
            .or_else(|| c.source_location.as_ref().map(|x| json!(x))),
    );
    put("band", c.band.as_ref().map(|x| json!(x)));
    put("signal_dbm", c.signal_dbm.map(|x| json!(x)));
    put("signal_bars", c.signal_bars.map(|x| json!(x)));
    put("connection_type", Some(json!(c.connection)));
    put("last_active", c.last_active.as_ref().map(|x| json!(x)));
    put("usage_down_mbps", c.usage_down_mbps.map(|x| json!(x)));
    put("usage_up_mbps", c.usage_up_mbps.map(|x| json!(x)));
    put("paused", c.paused.map(|x| json!(x)));
    put("profile", c.profile.as_ref().map(|x| json!(x)));
    put("guest", c.is_guest.map(|x| json!(x)));
    Value::Object(m)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::fixtures::sample;

    #[derive(Default)]
    pub struct Rec(pub Vec<(String, String, bool)>);
    impl Sink for Rec {
        fn publish(&mut self, t: &str, p: &str, r: bool) {
            self.0.push((t.into(), p.into(), r));
        }
    }
    impl Rec {
        fn find(&self, t: &str) -> Option<&str> {
            self.0
                .iter()
                .rev()
                .find(|(x, _, _)| x == t)
                .map(|(_, p, _)| p.as_str())
        }
        fn count_prefix(&self, p: &str) -> usize {
            self.0.iter().filter(|(t, _, _)| t.starts_with(p)).count()
        }
    }

    fn publisher(mode: ClientMode) -> Publisher<Rec> {
        Publisher::new(
            Rec::default(),
            "homeassistant",
            "flynnos/network/topology",
            262_144,
            mode,
        )
    }

    #[test]
    fn iso_time() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_796_637_600), "2026-12-07T10:00:00Z");
        assert_eq!(iso_utc(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn one_device_per_node_plus_network_and_reader() {
        let mut p = publisher(ClientMode::All);
        p.publish_network(&sample(), "t", 1);
        let configs: Vec<Value> = p
            .sink()
            .0
            .iter()
            .filter(|(t, _, _)| t.ends_with("/config"))
            .map(|(_, c, _)| serde_json::from_str(c).unwrap())
            .collect();
        let mut devices: Vec<String> = configs
            .iter()
            .filter_map(|c| c["device"]["identifiers"][0].as_str().map(String::from))
            .collect();
        devices.sort();
        devices.dedup();
        assert_eq!(
            devices,
            vec![
                "flynnos_eero_net1001",
                "flynnos_eero_net1001_node501",
                "flynnos_eero_net1001_node502",
                "flynnos_eero_net1001_node503",
            ]
        );
        // five entities per node
        assert_eq!(
            p.sink()
                .count_prefix("homeassistant/sensor/flynnos_eero/net1001_node501_"),
            5
        );
        // node devices hang off the network device
        let n = configs
            .iter()
            .find(|c| c["unique_id"] == "flynnos_eero_net1001_node502_status")
            .unwrap();
        assert_eq!(n["device"]["via_device"], "flynnos_eero_net1001");
        assert_eq!(n["device"]["name"], "eero Shed Test");
        assert_eq!(n["availability"][0]["topic"], STATUS_TOPIC);
        assert_eq!(n["availability"][1]["topic"], READER_TOPIC);
        assert_eq!(n["availability_mode"], "all");
    }

    #[test]
    fn node_and_network_states() {
        let mut p = publisher(ClientMode::All);
        p.publish_network(&sample(), "t", 1);
        let s: Value =
            serde_json::from_str(p.sink().find("flynnos/eero/node/1001/502/state").unwrap())
                .unwrap();
        assert_eq!(s["backhaul"], "wireless");
        assert_eq!(s["mesh_bars"], 3);
        assert_eq!(s["clients"], 1);
        assert_eq!(s["firmware"], "v9.9.9-1");
        let n: Value =
            serde_json::from_str(p.sink().find("flynnos/eero/network/1001/state").unwrap())
                .unwrap();
        assert_eq!(n["wan_status"], "connected");
        assert_eq!(n["speed_down_mbps"], 910.0);
        assert_eq!(n["clients"], 4);
        assert!(n["speed_latency_ms"].is_null());
        // latency is not announced until eero sends it
        assert!(
            p.sink()
                .find("homeassistant/sensor/flynnos_eero/net1001_speed_latency/config")
                .is_none()
        );
    }

    #[test]
    fn latency_entity_appears_once_seen_and_stays() {
        let mut p = publisher(ClientMode::All);
        let mut net = sample();
        net.speed.as_mut().unwrap().latency_ms = Some(14.0);
        p.publish_network(&net, "t", 1);
        assert!(
            p.sink()
                .find("homeassistant/sensor/flynnos_eero/net1001_speed_latency/config")
                .is_some()
        );
        net.speed.as_mut().unwrap().latency_ms = None;
        p.publish_network(&net, "t", 1);
        assert!(
            p.sink()
                .find("homeassistant/sensor/flynnos_eero/net1001_speed_latency/config")
                .unwrap()
                != ""
        );
    }

    #[test]
    fn trackers_all_or_named() {
        let mut p = publisher(ClientMode::All);
        p.publish_network(&sample(), "t", 1);
        assert_eq!(p.sink().count_prefix("homeassistant/device_tracker/"), 5);

        let mut p = publisher(ClientMode::Named(vec![
            "test laptop".into(),
            "00:00:5E:00:53:04".into(),
            "test-cam".into(),
        ]));
        p.publish_network(&sample(), "t", 1);
        assert_eq!(p.sink().count_prefix("homeassistant/device_tracker/"), 3);
        assert_eq!(
            p.sink().find("flynnos/eero/client/00005e005301/state"),
            Some("home")
        );
        assert_eq!(
            p.sink().find("flynnos/eero/client/00005e005304/state"),
            Some("not_home")
        );
        assert!(
            p.sink()
                .find("flynnos/eero/client/00005e005303/state")
                .is_none()
        );
    }

    #[test]
    fn tracker_attributes_have_the_fields_we_promised() {
        let mut p = publisher(ClientMode::All);
        p.publish_network(&sample(), "t", 1);
        let a: Value = serde_json::from_str(
            p.sink()
                .find("flynnos/eero/client/00005e005301/attributes")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(a["name"], "Test Laptop");
        assert_eq!(a["mac"], "00:00:5e:00:53:01");
        assert_eq!(a["ip"], "192.0.2.21");
        assert_eq!(a["maker"], "Synthetic Co");
        assert_eq!(a["node"], "Hall Test");
        assert_eq!(a["band"], "5 GHz");
        assert_eq!(a["signal_dbm"], -52);
        assert_eq!(a["connection_type"], "wireless");
        assert_eq!(a["last_active"], "2026-12-07T10:00:00+00:00");
        assert_eq!(a["usage_down_mbps"], 12.3);
        let cfg: Value = serde_json::from_str(
            p.sink()
                .find("homeassistant/device_tracker/flynnos_eero/client_00005e005301/config")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(cfg["source_type"], "router");
        assert!(cfg["name"].is_null());
        assert_eq!(cfg["device"]["name"], "Test Laptop");
        assert_eq!(cfg["device"]["connections"][0][1], "00:00:5e:00:53:01");
    }

    #[test]
    fn topology_topic_is_retained_and_the_sensor_is_capped() {
        let mut p = publisher(ClientMode::All);
        p.publish_network(&sample(), "2026-12-07T10:00:00Z", 1);
        let (_, body, retain) = p
            .sink()
            .0
            .iter()
            .find(|(t, _, _)| t == "flynnos/network/topology")
            .unwrap();
        assert!(*retain);
        let v: Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["updated"], "2026-12-07T10:00:00Z");
        assert!(p.sink().find(TOPOLOGY_ATTRS).unwrap().len() <= topology::SENSOR_MAX_BYTES);
        assert_eq!(p.sink().find(TOPOLOGY_STATE), Some("4"));
    }

    #[test]
    fn discovery_is_sent_once_resent_on_a_new_generation_and_removed_when_gone() {
        let mut p = publisher(ClientMode::All);
        let mut net = sample();
        p.publish_network(&net, "t", 1);
        let first = p.sink().count_prefix("homeassistant/");
        p.publish_network(&net, "t", 1);
        assert_eq!(p.sink().count_prefix("homeassistant/"), first, "no repeat");
        p.publish_network(&net, "t", 2);
        assert!(
            p.sink().count_prefix("homeassistant/") > first,
            "HA restarted"
        );
        let before = p.sink().0.len();
        net.clients.remove(3); // the phone
        p.publish_network(&net, "t", 2);
        let removed: Vec<_> = p.sink().0[before..]
            .iter()
            .filter(|(t, c, _)| t.starts_with("homeassistant/") && c.is_empty())
            .collect();
        assert_eq!(removed.len(), 1);
        assert!(removed[0].0.contains("client_00005e005304"));
        for t in [
            "flynnos/eero/client/00005e005304/state",
            "flynnos/eero/client/00005e005304/attributes",
        ] {
            assert_eq!(p.sink().find(t), Some(""), "{t} cleared");
        }
    }

    #[test]
    fn a_client_that_left_while_the_reader_was_stopped_is_removed() {
        let file = std::env::temp_dir().join(format!("eero-announced-{}", std::process::id()));
        // a topic that is not this reader's own must never be cleared
        let other = "homeassistant/sensor/other_app/temp/config";
        std::fs::write(&file, format!("{other}\n")).unwrap();
        let mut net = sample();
        let mut p = publisher(ClientMode::All).with_state_file(file.clone());
        p.publish_network(&net, "t", 1);
        net.clients.remove(3); // the phone
        let mut p = publisher(ClientMode::All).with_state_file(file.clone());
        p.publish_network(&net, "t", 1);
        let removed: Vec<&str> = p
            .sink()
            .0
            .iter()
            .filter(|(t, c, _)| t.starts_with("homeassistant/") && c.is_empty())
            .map(|(t, _, _)| t.as_str())
            .collect();
        assert_eq!(removed.len(), 1, "{removed:?}");
        assert!(removed[0].contains("client_00005e005304"));
        assert_eq!(
            p.sink().find("flynnos/eero/client/00005e005304/attributes"),
            Some("")
        );
        let kept = std::fs::read_to_string(&file).unwrap();
        assert!(!kept.contains("client_00005e005304"), "{kept}");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_reply_without_a_device_list_removes_nothing() {
        let mut p = publisher(ClientMode::All);
        let mut net = sample();
        p.publish_network(&net, "t", 1);
        let removed = |p: &Publisher<Rec>| {
            p.sink()
                .0
                .iter()
                .filter(|(t, c, _)| t.starts_with("homeassistant/") && c.is_empty())
                .count()
        };
        net.clients.clear();
        net.nodes.clear();
        (net.has_clients, net.has_nodes) = (false, false);
        p.publish_network(&net, "t", 1);
        assert_eq!(removed(&p), 0);
        assert_eq!(
            p.sink().find("flynnos/eero/client/00005e005301/state"),
            Some("None")
        );
        let node: Value =
            serde_json::from_str(p.sink().find("flynnos/eero/node/1001/502/state").unwrap())
                .unwrap();
        assert!(node["status"].is_null());
        // a list that is there and shorter does remove
        (net.has_clients, net.has_nodes) = (true, true);
        p.publish_network(&net, "t", 1);
        assert!(removed(&p) > 0);
    }

    #[test]
    fn reader_state_and_availability() {
        let mut p = publisher(ClientMode::All);
        p.publish_reader(ReaderState::LoginRequired, None, false, 1);
        assert_eq!(p.sink().find(READER_TOPIC), Some("online"));
        assert_eq!(p.sink().find(STATUS_TOPIC), Some("offline"));
        let s: Value = serde_json::from_str(p.sink().find(READER_STATE).unwrap()).unwrap();
        assert_eq!(s["status"], "login_required");
        p.goodbye();
        assert_eq!(p.sink().find(STATUS_TOPIC), Some("offline"));
        assert_eq!(p.sink().find(READER_TOPIC), Some("offline"));
    }

    fn availability_order(fresh: bool) -> Vec<(String, String)> {
        let mut p = publisher(ClientMode::All);
        p.publish_reader(ReaderState::CloudError, None, fresh, 1);
        p.sink()
            .0
            .iter()
            .filter(|(t, _, _)| t == STATUS_TOPIC || t == READER_TOPIC)
            .map(|(t, c, _)| (t.clone(), c.clone()))
            .collect()
    }

    #[test]
    fn stale_data_goes_offline_before_the_reader_says_online() {
        assert_eq!(
            availability_order(false),
            [
                (STATUS_TOPIC.to_string(), "offline".to_string()),
                (READER_TOPIC.to_string(), "online".to_string()),
            ]
        );
    }

    #[test]
    fn fresh_data_keeps_the_reader_online_first() {
        assert_eq!(
            availability_order(true),
            [
                (READER_TOPIC.to_string(), "online".to_string()),
                (STATUS_TOPIC.to_string(), "online".to_string()),
            ]
        );
    }

    #[test]
    fn missing_wan_and_connected_fields_are_unknown_not_down_or_away() {
        let net = serde_json::json!({"name": "N", "health": {"internet": {}}});
        let devices = serde_json::json!([{"mac": "00:00:5e:00:53:09"}]);
        let net = crate::model::parse_network("/2.2/networks/1001", &net, None, &devices);
        let mut p = publisher(ClientMode::All);
        p.publish_network(&net, "t", 1);
        let s: Value =
            serde_json::from_str(p.sink().find("flynnos/eero/network/1001/state").unwrap())
                .unwrap();
        assert!(s["wan_up"].is_null());
        let cfg = p
            .sink()
            .find("homeassistant/binary_sensor/flynnos_eero/net1001_wan_up/config")
            .unwrap();
        assert!(cfg.contains("'None' if value_json.wan_up is none"), "{cfg}");
        assert_eq!(
            p.sink().find("flynnos/eero/client/00005e005309/state"),
            Some("None")
        );
    }

    #[test]
    fn nothing_published_carries_a_token_or_serial() {
        let mut p = publisher(ClientMode::All);
        p.publish_reader(ReaderState::Ok, Some("t"), true, 1);
        p.publish_network(&sample(), "t", 1);
        for (t, body, _) in &p.sink().0 {
            assert!(!body.contains("SYNTH05"), "serial in {t}");
            assert!(!body.to_lowercase().contains("token"), "token word in {t}");
        }
    }
}
