//! The latest allowlisted values and how fresh they are.
//!
//! [`Tiles`] holds one reading per allowlisted entity and the state of the
//! link to Home Assistant. Nothing else is kept: no history, no attributes
//! except the unit. Anything about an entity that is not on the allowlist is
//! dropped at [`Tiles::apply_event`] (RL-62). [`Tiles::view`] is the JSON the
//! Portal serves; every value in it is labelled outside data (D-090).
//!
//! Freshness is about the link, not the value: Home Assistant only sends a
//! change, so a flat battery percentage is still true while the subscription
//! is alive and heard from. When the link is down, or silent for
//! [`STALE_AFTER_MS`], every tile says stale and how long ago it last heard
//! (RL-16: never a made-up number, never a quiet old one).

use crate::config::{HaRead, TileCfg};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// Silence longer than this makes the tiles stale. The reader pings every
/// 30 s, so a live link is heard from well inside it.
pub const STALE_AFTER_MS: i64 = 90_000;
/// Longest state text kept (Home Assistant's own limit is 255).
const STATE_MAX: usize = 255;
const UNIT_MAX: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Trying to connect (or between tries before the first success).
    Connecting,
    /// Subscribed and listening.
    Up,
    /// Not connected: refused, closed or silent.
    Down,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Reading {
    state: String,
    unit: Option<String>,
    /// Home Assistant's own `last_updated`, ms since the epoch.
    changed_ms: Option<i64>,
}

/// One entity's latest state as the maintenance meters read it: the text as
/// Home Assistant sent it, and whether the link says it is still true.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Latest {
    pub state: String,
    pub unit: Option<String>,
    /// Same rule as the tiles' `ok`: the link is up and was heard from
    /// within [`STALE_AFTER_MS`]. A stale value is never recorded (RL-16).
    pub fresh: bool,
}

struct Inner {
    link: Link,
    /// Any frame from Home Assistant: the last time the link was known alive.
    heard_ms: Option<i64>,
    values: HashMap<String, Reading>,
}

pub struct Tiles {
    configured: bool,
    layout: Vec<TileCfg>,
    allow: HashSet<String>,
    inner: Mutex<Inner>,
}

fn clean(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

/// Home Assistant's float seconds to whole milliseconds.
fn ms(v: &Value) -> Option<i64> {
    v.as_f64()
        .filter(|f| f.is_finite() && *f > 0.0 && *f < 1.0e11)
        .map(|f| (f * 1000.0) as i64)
}

fn unit_of(attrs: &Value) -> Option<Option<String>> {
    attrs.get("unit_of_measurement").map(|u| match u {
        Value::String(s) if !s.is_empty() => Some(clean(s, UNIT_MAX)),
        _ => None,
    })
}

impl Tiles {
    /// The store for a configuration. When the reader has nothing to do
    /// (off, or no entity listed) the view says "not configured" and shows no
    /// tile.
    pub fn new(cfg: &HaRead) -> Tiles {
        let configured = cfg.active();
        Tiles {
            configured,
            layout: if configured {
                cfg.tiles.clone()
            } else {
                Vec::new()
            },
            allow: cfg.entity_ids().into_iter().collect(),
            inner: Mutex::new(Inner {
                link: Link::Connecting,
                heard_ms: None,
                values: HashMap::new(),
            }),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn configured(&self) -> bool {
        self.configured
    }

    pub fn link(&self) -> Link {
        self.inner().link
    }

    pub fn set_link(&self, link: Link) {
        self.inner().link = link;
    }

    /// Something came from Home Assistant: the link is alive as of `now`.
    pub fn heard(&self, now: i64) {
        self.inner().heard_ms = Some(now);
    }

    /// Forget every reading. Called at the start of each subscription, so a
    /// value Home Assistant does not send again in the new session is unknown,
    /// not an old number that looks fresh.
    pub fn clear_values(&self) {
        self.inner().values.clear();
    }

    /// The latest state of one allowlisted entity, with its freshness as of
    /// `now`; `None` when it has no value (never reported, or removed).
    pub fn latest(&self, id: &str, now: i64) -> Option<Latest> {
        let g = self.inner();
        let fresh = Self::fresh(&g, now);
        g.values.get(id).map(|r| Latest {
            state: r.state.clone(),
            unit: r.unit.clone(),
            fresh,
        })
    }

    /// Milliseconds since Home Assistant was last heard, if ever.
    pub fn silent_for(&self, now: i64) -> Option<i64> {
        self.inner().heard_ms.map(|h| (now - h).max(0))
    }

    /// Take one `subscribe_entities` event body (`a` added, `c` changed, `r`
    /// removed). Only allowlisted entities are read; the count of dropped
    /// ones is returned (for a log line that never carries a value).
    pub fn apply_event(&self, ev: &Value) -> usize {
        let mut dropped = 0;
        let mut g = self.inner();
        if let Some(a) = ev.get("a").and_then(Value::as_object) {
            for (id, body) in a {
                if !self.allow.contains(id) {
                    dropped += 1;
                    continue;
                }
                if let Some(s) = body.get("s").and_then(Value::as_str) {
                    let unit = body.get("a").and_then(unit_of).unwrap_or(None);
                    g.values.insert(
                        id.clone(),
                        Reading {
                            state: clean(s, STATE_MAX),
                            unit,
                            changed_ms: body.get("lu").and_then(ms),
                        },
                    );
                }
            }
        }
        if let Some(c) = ev.get("c").and_then(Value::as_object) {
            for (id, body) in c {
                if !self.allow.contains(id) {
                    dropped += 1;
                    continue;
                }
                let plus = body.get("+");
                let minus = body.get("-");
                let Some(r) = g.values.get_mut(id) else {
                    // a change to something never added: wait for its `a`
                    continue;
                };
                if let Some(p) = plus {
                    if let Some(s) = p.get("s").and_then(Value::as_str) {
                        r.state = clean(s, STATE_MAX);
                    }
                    if let Some(u) = p.get("a").and_then(unit_of) {
                        r.unit = u;
                    }
                    if let Some(t) = p.get("lu").and_then(ms) {
                        r.changed_ms = Some(t);
                    }
                }
                if let Some(gone) = minus.and_then(|m| m.get("a")).and_then(Value::as_array)
                    && gone.iter().any(|k| k == "unit_of_measurement")
                {
                    r.unit = None;
                }
            }
        }
        if let Some(r) = ev.get("r").and_then(Value::as_array) {
            for id in r.iter().filter_map(Value::as_str) {
                if self.allow.contains(id) {
                    g.values.remove(id);
                } else {
                    dropped += 1;
                }
            }
        }
        dropped
    }

    fn fresh(g: &Inner, now: i64) -> bool {
        g.link == Link::Up && g.heard_ms.is_some_and(|h| now - h <= STALE_AFTER_MS)
    }

    /// The Portal's answer. Shape:
    ///
    /// `{configured, source, provenance, link, now_ms, heard_ms, tiles: [{id,
    /// label, state, age_s, entities: [{id, label, status, state, unit,
    /// changed_ms}]}]}`.
    ///
    /// Tile `state`: `fresh` (link alive and a value), `stale` (a value, but
    /// the link is down or silent: grey, with `age_s` since last heard),
    /// `unknown` (no value). Entity `status`: `ok`, `stale`, `unavailable`
    /// (Home Assistant says so) or `unknown` (no value yet, or Home
    /// Assistant says unknown); `state` is null unless `ok` or `stale`.
    pub fn view(&self, now: i64) -> Value {
        let g = self.inner();
        let fresh = Self::fresh(&g, now);
        let link = if !self.configured {
            "off"
        } else {
            match g.link {
                Link::Connecting => "connecting",
                Link::Down => "down",
                Link::Up if fresh => "up",
                Link::Up => "stale",
            }
        };
        let tiles: Vec<Value> = self
            .layout
            .iter()
            .map(|t| {
                let mut any_value = false;
                let ents: Vec<Value> = t
                    .entities
                    .iter()
                    .map(|e| {
                        let mut o = Map::new();
                        o.insert("id".into(), json!(e.id));
                        o.insert("label".into(), json!(e.label));
                        let (status, state, unit, changed) = match g.values.get(&e.id) {
                            None => ("unknown", None, None, None),
                            Some(r) if r.state == "unavailable" => {
                                ("unavailable", None, None, r.changed_ms)
                            }
                            Some(r) if r.state == "unknown" => {
                                ("unknown", None, None, r.changed_ms)
                            }
                            Some(r) => {
                                any_value = true;
                                (
                                    if fresh { "ok" } else { "stale" },
                                    Some(r.state.clone()),
                                    r.unit.clone(),
                                    r.changed_ms,
                                )
                            }
                        };
                        o.insert("status".into(), json!(status));
                        o.insert("state".into(), json!(state));
                        o.insert("unit".into(), json!(unit));
                        o.insert("changed_ms".into(), json!(changed));
                        Value::Object(o)
                    })
                    .collect();
                let (state, age) = match (any_value, fresh) {
                    (true, true) => ("fresh", None),
                    (true, false) => ("stale", g.heard_ms.map(|h| ((now - h).max(0)) / 1000)),
                    (false, _) => ("unknown", None),
                };
                json!({
                    "id": t.id,
                    "label": t.label,
                    "state": state,
                    "age_s": age,
                    "entities": ents,
                })
            })
            .collect();
        json!({
            "configured": self.configured,
            "source": "home_assistant",
            "provenance": "outside",
            "link": link,
            "now_ms": now,
            "heard_ms": g.heard_ms,
            "tiles": tiles,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;

    const T0: i64 = 1_800_000_000_000;

    fn tiles() -> Tiles {
        let c = parse(
            r#"
enabled = true
host = "h"
port = 80
token_file = "/t"
[[tile]]
id = "power"
label = "Power"
entities = ["sensor.battery", { id = "sensor.solar", label = "Solar" }]
[[tile]]
id = "gen"
entities = ["binary_sensor.gen"]
"#
            .parse::<toml::Table>()
            .unwrap(),
        )
        .unwrap();
        Tiles::new(&c)
    }

    fn added() -> Value {
        json!({"a": {
            "sensor.battery": {"s": "84", "a": {"unit_of_measurement": "%", "friendly_name": "secret name"}, "lu": 1_799_999_000.5},
            "sensor.solar": {"s": "unavailable", "a": {}, "lu": 1_799_999_001.0},
            "sensor.not_listed": {"s": "123", "a": {}, "lu": 1.0}
        }})
    }

    #[test]
    fn nothing_is_shown_until_configured() {
        let off = Tiles::new(&HaRead::default());
        let v = off.view(T0);
        assert_eq!(v["configured"], false);
        assert_eq!(v["link"], "off");
        assert_eq!(v["tiles"], json!([]));
        // enabled but nothing allowlisted is the same
        let c = parse(
            "enabled = true\nhost = \"h\"\nport = 80\ntoken_file = \"/t\""
                .parse::<toml::Table>()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(Tiles::new(&c).view(T0)["configured"], false);
    }

    #[test]
    fn no_value_is_unknown_never_a_number() {
        let t = tiles();
        let v = t.view(T0);
        assert_eq!(v["configured"], true);
        assert_eq!(v["link"], "connecting");
        let p = &v["tiles"][0];
        assert_eq!(p["state"], "unknown");
        assert_eq!(p["entities"][0]["status"], "unknown");
        assert!(p["entities"][0]["state"].is_null());
        assert!(v["heard_ms"].is_null());
    }

    #[test]
    fn only_allowlisted_entities_cross_and_the_rest_is_counted() {
        let t = tiles();
        assert_eq!(t.apply_event(&added()), 1);
        t.set_link(Link::Up);
        t.heard(T0);
        let v = t.view(T0 + 1000);
        let text = v.to_string();
        assert!(!text.contains("not_listed"));
        assert!(!text.contains("123"));
        assert!(!text.contains("friendly_name") && !text.contains("secret name"));
        let b = &v["tiles"][0]["entities"][0];
        assert_eq!(b["status"], "ok");
        assert_eq!(b["state"], "84");
        assert_eq!(b["unit"], "%");
        assert_eq!(b["changed_ms"], 1_799_999_000_500i64);
        assert_eq!(v["provenance"], "outside");
        assert_eq!(v["tiles"][0]["state"], "fresh");
        // HA says unavailable: said so, no value
        let s = &v["tiles"][0]["entities"][1];
        assert_eq!(s["status"], "unavailable");
        assert!(s["state"].is_null());
        // a tile whose entity never reported is unknown
        assert_eq!(v["tiles"][1]["state"], "unknown");
        // changes and removals of unlisted entities are dropped too
        let d = t.apply_event(&json!({
            "c": {"sensor.other": {"+": {"s": "9"}}},
            "r": ["sensor.gone"]
        }));
        assert_eq!(d, 2);
    }

    #[test]
    fn changes_merge_into_the_last_value() {
        let t = tiles();
        t.apply_event(&added());
        t.apply_event(&json!({"c": {"sensor.battery": {"+": {"s": "85", "lu": 1_800_000_000.0}}}}));
        t.set_link(Link::Up);
        t.heard(T0);
        let b = &t.view(T0)["tiles"][0]["entities"][0];
        assert_eq!(b["state"], "85");
        assert_eq!(b["unit"], "%", "the unit stays when only the state changed");
        t.apply_event(&json!({"c": {"sensor.battery": {"-": {"a": ["unit_of_measurement"]}}}}));
        assert!(t.view(T0)["tiles"][0]["entities"][0]["unit"].is_null());
        // a change for an entity never added makes no value
        t.apply_event(&json!({"c": {"binary_sensor.gen": {"+": {"s": "on"}}}}));
        assert_eq!(t.view(T0)["tiles"][1]["state"], "unknown");
        // removal
        t.apply_event(&json!({"r": ["sensor.battery"]}));
        assert_eq!(t.view(T0)["tiles"][0]["entities"][0]["status"], "unknown");
    }

    #[test]
    fn a_down_or_silent_link_greys_the_tile_and_shows_its_age() {
        let t = tiles();
        t.apply_event(&added());
        t.set_link(Link::Up);
        t.heard(T0);
        assert_eq!(t.view(T0 + STALE_AFTER_MS)["tiles"][0]["state"], "fresh");
        // silent past the limit: stale, last value kept, age since heard
        let v = t.view(T0 + STALE_AFTER_MS + 1_000);
        assert_eq!(v["link"], "stale");
        assert_eq!(v["tiles"][0]["state"], "stale");
        assert_eq!(v["tiles"][0]["age_s"], 91);
        assert_eq!(v["tiles"][0]["entities"][0]["status"], "stale");
        assert_eq!(v["tiles"][0]["entities"][0]["state"], "84");
        // link down, heard a while ago
        t.set_link(Link::Down);
        let v = t.view(T0 + 600_000);
        assert_eq!(v["link"], "down");
        assert_eq!(v["tiles"][0]["state"], "stale");
        assert_eq!(v["tiles"][0]["age_s"], 600);
        // back: fresh again once heard
        t.set_link(Link::Up);
        t.heard(T0 + 610_000);
        assert_eq!(t.view(T0 + 611_000)["tiles"][0]["state"], "fresh");
        assert_eq!(t.silent_for(T0 + 611_000), Some(1_000));
    }

    #[test]
    fn latest_gives_the_raw_state_and_its_freshness() {
        let t = tiles();
        assert_eq!(t.latest("sensor.battery", T0), None, "no value yet");
        t.apply_event(&added());
        t.set_link(Link::Up);
        t.heard(T0);
        let l = t.latest("sensor.battery", T0).unwrap();
        assert_eq!(
            (l.state.as_str(), l.unit.as_deref(), l.fresh),
            ("84", Some("%"), true)
        );
        // HA's own words come through as they are; the caller decides
        assert_eq!(t.latest("sensor.solar", T0).unwrap().state, "unavailable");
        // not on the allowlist: nothing
        assert_eq!(t.latest("sensor.not_listed", T0), None);
        // silent past the limit: the value is kept, and says it is stale
        assert!(
            !t.latest("sensor.battery", T0 + STALE_AFTER_MS + 1)
                .unwrap()
                .fresh
        );
        t.set_link(Link::Down);
        assert!(!t.latest("sensor.battery", T0).unwrap().fresh);
    }

    #[test]
    fn clearing_forgets_every_reading() {
        let t = tiles();
        t.apply_event(&added());
        t.set_link(Link::Up);
        t.heard(T0);
        t.clear_values();
        let v = t.view(T0);
        assert_eq!(v["tiles"][0]["entities"][0]["status"], "unknown");
        assert!(v["tiles"][0]["entities"][0]["state"].is_null());
        assert_eq!(v["tiles"][0]["state"], "unknown");
    }

    #[test]
    fn texts_are_trimmed_and_cleaned() {
        let t = tiles();
        let long = "x".repeat(400);
        t.apply_event(&json!({"a": {"sensor.battery": {"s": format!("a\u{7}{long}"), "a": {"unit_of_measurement": "kilo\nwatt-hours-per-year-long"}}}}));
        t.set_link(Link::Up);
        t.heard(T0);
        let e = &t.view(T0)["tiles"][0]["entities"][0];
        let s = e["state"].as_str().unwrap();
        assert_eq!(s.chars().count(), 255);
        assert!(!s.chars().any(char::is_control));
        assert!(e["unit"].as_str().unwrap().chars().count() <= 16);
    }
}
