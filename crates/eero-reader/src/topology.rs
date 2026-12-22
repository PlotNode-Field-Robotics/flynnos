//! The network graph: nodes, clients and edges, as one compact JSON value.
//!
//! Edges point **up**, toward the internet: client to node, node to the node
//! it hangs off (or the gateway), gateway to `internet`. Each edge carries what
//! eero tells us about that link (signal, band, bars, usage).
//!
//! `inferred: true` on a node edge means eero gave no parent for that node, so
//! it is drawn to the gateway (see `docs/design/eero-api.md`).

use crate::model::{Client, Network, Node};
use serde_json::{Map, Value, json};

pub const INTERNET: &str = "internet";
/// Home Assistant keeps at most 16 KiB of attributes in its database.
pub const SENSOR_MAX_BYTES: usize = 16_000;

pub fn node_id(n: &Node) -> String {
    format!("node:{}", n.id)
}
pub fn client_id(c: &Client) -> String {
    format!("client:{}", c.mac_id())
}

/// Which node a client is on: `source.url`, then the serial, then the room name.
pub fn client_node<'a>(c: &Client, nodes: &'a [Node]) -> Option<&'a Node> {
    if let Some(u) = &c.source_url {
        let id = crate::api::id_from_link(u);
        if let Some(n) = nodes.iter().find(|n| Some(&n.id) == id.as_ref()) {
            return Some(n);
        }
    }
    if let Some(s) = &c.source_serial
        && let Some(n) = nodes.iter().find(|n| n.serial.as_ref() == Some(s))
    {
        return Some(n);
    }
    let loc = c.source_location.as_ref()?.to_ascii_lowercase();
    nodes
        .iter()
        .find(|n| n.location.to_ascii_lowercase() == loc)
}

fn put<V: Into<Value>>(m: &mut Map<String, Value>, k: &str, v: Option<V>) {
    if let Some(v) = v {
        m.insert(k.into(), v.into());
    }
}

/// The full graph. `updated` is an ISO 8601 UTC time from the caller.
pub fn build(net: &Network, updated: &str) -> Value {
    let gateway = net.nodes.iter().find(|n| n.gateway);

    let nodes: Vec<Value> = net
        .nodes
        .iter()
        .map(|n| {
            let mut m = Map::new();
            m.insert("id".into(), json!(node_id(n)));
            m.insert("name".into(), json!(n.location));
            m.insert("model".into(), json!(n.model));
            m.insert("status".into(), json!(n.status));
            m.insert("gateway".into(), json!(n.gateway));
            m.insert("backhaul".into(), json!(n.backhaul));
            put(&mut m, "mesh_bars", n.mesh_bars);
            put(&mut m, "firmware", n.firmware.clone());
            put(&mut m, "update", n.update_available);
            put(&mut m, "clients", n.clients);
            Value::Object(m)
        })
        .collect();

    let mut clients: Vec<&Client> = net
        .clients
        .iter()
        .filter(|c| c.connected == Some(true))
        .collect();
    clients.sort_by_key(|c| (c.name().to_ascii_lowercase(), c.mac.clone()));

    let mut client_vals = Vec::new();
    let mut edges = Vec::new();
    for c in clients {
        let node = client_node(c, &net.nodes);
        let mut m = Map::new();
        m.insert("id".into(), json!(client_id(c)));
        m.insert("name".into(), json!(c.name()));
        m.insert("mac".into(), json!(c.mac));
        put(&mut m, "ip", c.ip.clone());
        put(&mut m, "maker", c.maker.clone());
        put(&mut m, "type", c.device_type.clone());
        m.insert("connection".into(), json!(c.connection));
        if let Some(n) = node {
            m.insert("node".into(), json!(node_id(n)));
        }
        client_vals.push(Value::Object(m));

        if let Some(n) = node {
            let mut e = Map::new();
            e.insert("from".into(), json!(client_id(c)));
            e.insert("to".into(), json!(node_id(n)));
            let kind = if c.connection == "wired" {
                "ethernet"
            } else {
                "wifi"
            };
            e.insert("kind".into(), json!(kind));
            put(&mut e, "signal_dbm", c.signal_dbm);
            put(&mut e, "band", c.band.clone());
            put(&mut e, "bars", c.signal_bars);
            put(&mut e, "down_mbps", c.usage_down_mbps);
            put(&mut e, "up_mbps", c.usage_up_mbps);
            edges.push(Value::Object(e));
        }
    }

    for n in &net.nodes {
        if n.gateway {
            continue;
        }
        let explicit = n
            .upstream_link
            .as_deref()
            .and_then(crate::api::id_from_link)
            .and_then(|id| net.nodes.iter().find(|p| p.id == id && p.id != n.id));
        let (parent, inferred) = match explicit {
            Some(p) => (Some(p), false),
            None => (gateway, true),
        };
        if let Some(p) = parent {
            let mut e = Map::new();
            e.insert("from".into(), json!(node_id(n)));
            e.insert("to".into(), json!(node_id(p)));
            e.insert("kind".into(), json!(n.backhaul));
            put(&mut e, "bars", n.mesh_bars);
            if inferred {
                e.insert("inferred".into(), json!(true));
            }
            edges.push(Value::Object(e));
        }
    }

    if let Some(g) = gateway {
        let mut e = Map::new();
        e.insert("from".into(), json!(node_id(g)));
        e.insert("to".into(), json!(INTERNET));
        e.insert("kind".into(), json!("wan"));
        put(&mut e, "status", net.internet_status.clone());
        if let Some(s) = &net.speed {
            put(&mut e, "down_mbps", s.down_mbps);
            put(&mut e, "up_mbps", s.up_mbps);
        }
        edges.push(Value::Object(e));
    }

    let mut netm = Map::new();
    netm.insert("id".into(), json!(net.id));
    netm.insert("name".into(), json!(net.name));
    put(&mut netm, "status", net.status.clone());
    put(&mut netm, "internet", net.internet_status.clone());
    put(&mut netm, "isp_up", net.isp_up);
    netm.insert("clients".into(), json!(net.clients_count));
    if let Some(s) = &net.speed {
        let mut sm = Map::new();
        put(&mut sm, "down_mbps", s.down_mbps);
        put(&mut sm, "up_mbps", s.up_mbps);
        put(&mut sm, "latency_ms", s.latency_ms);
        put(&mut sm, "date", s.date.clone());
        netm.insert("speed_test".into(), Value::Object(sm));
    }

    json!({
        "v": 1,
        "updated": updated,
        "network": Value::Object(netm),
        "internet": {"id": INTERNET},
        "nodes": nodes,
        "clients": client_vals,
        "edges": edges,
    })
}

fn len(v: &Value) -> usize {
    v.to_string().len()
}

/// Shrink to at most `max` bytes: first drop the optional per-client detail,
/// then drop clients (last by name first), counting them in `truncated`.
/// Nodes and the internet edge are never dropped.
pub fn fit(mut v: Value, max: usize) -> (String, usize) {
    if len(&v) <= max {
        return (v.to_string(), 0);
    }
    // stage 1: lean clients and edges
    if let Some(cs) = v.get_mut("clients").and_then(Value::as_array_mut) {
        for c in cs {
            if let Some(o) = c.as_object_mut() {
                for k in ["ip", "maker", "type", "mac", "connection"] {
                    o.remove(k);
                }
            }
        }
    }
    if let Some(es) = v.get_mut("edges").and_then(Value::as_array_mut) {
        for e in es {
            if let Some(o) = e.as_object_mut()
                && o.get("kind").and_then(Value::as_str) != Some("wan")
            {
                o.remove("down_mbps");
                o.remove("up_mbps");
            }
        }
    }
    let mut dropped = 0usize;
    while len(&v) > max {
        let last = v
            .get_mut("clients")
            .and_then(Value::as_array_mut)
            .and_then(|a| a.pop());
        let Some(last) = last else { break };
        dropped += 1;
        if let Some(id) = last.get("id").and_then(Value::as_str)
            && let Some(es) = v.get_mut("edges").and_then(Value::as_array_mut)
        {
            es.retain(|e| e.get("from").and_then(Value::as_str) != Some(id));
        }
    }
    if dropped > 0 {
        v["truncated"] = json!(dropped);
    }
    (v.to_string(), dropped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::fixtures::sample;

    fn edge<'a>(t: &'a Value, from: &str, to: &str) -> Option<&'a Value> {
        t["edges"]
            .as_array()?
            .iter()
            .find(|e| e["from"] == from && e["to"] == to)
    }

    #[test]
    fn builds_the_graph() {
        let t = build(&sample(), "2026-12-07T10:00:00Z");
        assert_eq!(t["v"], 1);
        assert_eq!(t["nodes"].as_array().unwrap().len(), 3);
        // 4 connected clients (the offline phone is left out)
        assert_eq!(t["clients"].as_array().unwrap().len(), 4);
        assert_eq!(t["network"]["speed_test"]["down_mbps"], 910.0);
    }

    #[test]
    fn client_edges_carry_signal_band_and_usage() {
        let t = build(&sample(), "x");
        let e = edge(&t, "client:00005e005301", "node:501").unwrap();
        assert_eq!(e["kind"], "wifi");
        assert_eq!(e["signal_dbm"], -52);
        assert_eq!(e["band"], "5 GHz");
        assert_eq!(e["bars"], 4);
        assert_eq!(e["down_mbps"], 12.3);
        // matched by source.url / serial / room name respectively
        assert!(edge(&t, "client:00005e005302", "node:502").is_some());
        let wired = edge(&t, "client:00005e005303", "node:501").unwrap();
        assert_eq!(wired["kind"], "ethernet");
        assert!(wired.get("signal_dbm").is_none());
    }

    #[test]
    fn a_client_on_an_unknown_node_has_no_edge() {
        let t = build(&sample(), "x");
        let plug = t["clients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "client:00005e005305")
            .unwrap();
        assert!(plug.get("node").is_none());
        assert!(
            t["edges"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["from"] != "client:00005e005305")
        );
    }

    #[test]
    fn nodes_go_to_the_gateway_and_the_gateway_to_the_internet() {
        let t = build(&sample(), "x");
        let sat = edge(&t, "node:502", "node:501").unwrap();
        assert_eq!(sat["kind"], "wireless");
        assert_eq!(sat["bars"], 3);
        assert_eq!(sat["inferred"], true);
        assert_eq!(edge(&t, "node:503", "node:501").unwrap()["kind"], "wired");
        let wan = edge(&t, "node:501", INTERNET).unwrap();
        assert_eq!(wan["kind"], "wan");
        assert_eq!(wan["status"], "connected");
        assert_eq!(wan["up_mbps"], 38.4);
    }

    #[test]
    fn an_explicit_parent_is_used_and_not_marked_inferred() {
        let mut n = sample();
        n.nodes[2].upstream_link = Some("/2.2/eeros/502".into());
        let t = build(&n, "x");
        let e = edge(&t, "node:503", "node:502").unwrap();
        assert!(e.get("inferred").is_none());
        assert!(edge(&t, "node:503", "node:501").is_none());
    }

    #[test]
    fn no_gateway_means_no_node_edges_and_no_panic() {
        let mut n = sample();
        for x in &mut n.nodes {
            x.gateway = false;
        }
        let t = build(&n, "x");
        assert!(
            t["edges"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["to"] != INTERNET)
        );
    }

    #[test]
    fn fit_leaves_a_small_graph_alone() {
        let t = build(&sample(), "x");
        let (s, dropped) = fit(t.clone(), 1_000_000);
        assert_eq!(dropped, 0);
        assert_eq!(s, t.to_string());
    }

    #[test]
    fn fit_shrinks_to_the_cap_and_keeps_the_nodes() {
        let mut net = sample();
        let proto = net.clients[0].clone();
        for i in 0..400 {
            let mut c = proto.clone();
            c.nickname = Some(format!("Synthetic Client {i:03}"));
            c.mac = format!(
                "00:00:5e:{:02x}:{:02x}:{:02x}",
                i / 65536,
                (i / 256) % 256,
                i % 256
            );
            net.clients.push(c);
        }
        let full = build(&net, "x");
        assert!(len(&full) > SENSOR_MAX_BYTES);
        let (s, dropped) = fit(full, SENSOR_MAX_BYTES);
        assert!(s.len() <= SENSOR_MAX_BYTES, "{}", s.len());
        assert!(dropped > 0);
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["truncated"], dropped);
        assert_eq!(v["nodes"].as_array().unwrap().len(), 3);
        assert!(edge(&v, "node:501", INTERNET).is_some());
        // no edge points from a dropped client
        let ids: Vec<&str> = v["clients"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        for e in v["edges"].as_array().unwrap() {
            let f = e["from"].as_str().unwrap();
            assert!(!f.starts_with("client:") || ids.contains(&f));
        }
    }
}
