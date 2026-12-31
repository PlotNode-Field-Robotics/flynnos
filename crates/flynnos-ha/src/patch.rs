//! A few values of a saved config (an automation, script or scene) changed
//! by their place, so nobody retypes the whole of it (FT-336). This module
//! only changes the config value; reading and saving it are the tool's.
//!
//! A place is a JSON pointer (RFC 6901): `/actions/0/data/value`, and `-`
//! as the last part adds to the end of a list.

use serde_json::{Map, Value};

/// The most edits one call takes.
pub const MAX_EDITS: usize = 50;

/// One place and what to do there.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub at: String,
    /// The new value; `None` removes what is there.
    pub value: Option<Value>,
    /// What the caller believes is there now.
    pub was: Option<Value>,
}

/// One edit as made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    /// Where the old value was, if there was one.
    pub before: Option<String>,
    /// Where the new value is, if one was put.
    pub after: Option<String>,
    /// The part of the config this edit was allowed to change.
    scope: String,
}

impl Made {
    /// The place to name it by.
    pub fn at(&self) -> &str {
        self.after
            .as_deref()
            .or(self.before.as_deref())
            .unwrap_or_default()
    }
}

/// Why nothing was changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    Bad(String),
    /// `was` is not what is at this place.
    Differs(String),
}

/// `{"edits":[{"at":..,"value":..,"was":..} | {"at":..,"remove":true}],
/// "dry_run":false}`: the edits, and whether only to show them, which is
/// what a call that does not say gets.
pub fn parse(args: &Map<String, Value>) -> Result<(Vec<Edit>, bool), String> {
    const HOW: &str = "patch takes args {\"edits\":[{\"at\":\"/actions/0/data/value\",\"value\":5,\"was\":4}]} (or \"remove\":true instead of value), and optionally \"dry_run\":true";
    if args.keys().any(|k| k != "edits" && k != "dry_run") {
        return Err(HOW.into());
    }
    let dry = match args.get("dry_run") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("dry_run is true or false".into()),
    };
    let list = args
        .get("edits")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty() && l.len() <= MAX_EDITS)
        .ok_or(HOW)?;
    let mut edits = Vec::new();
    for e in list {
        let m = e.as_object().ok_or(HOW)?;
        if m.keys()
            .any(|k| !["at", "value", "was", "remove"].contains(&k.as_str()))
        {
            return Err(HOW.into());
        }
        let at = m.get("at").and_then(Value::as_str).ok_or(HOW)?;
        if !at.starts_with('/') {
            return Err(format!("{at:?} is not a place: it starts with /"));
        }
        if at == "/id" || at.starts_with("/id/") {
            return Err("the id says which config this is: it is not edited".into());
        }
        let value = match (m.get("value"), m.get("remove")) {
            (Some(v), None) => Some(v.clone()),
            (None, Some(Value::Bool(true))) => None,
            _ => return Err(format!("{at}: send value, or \"remove\":true, one of them")),
        };
        edits.push(Edit {
            at: at.to_owned(),
            value,
            was: m.get("was").cloned(),
        });
    }
    Ok((edits, dry))
}

fn under(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|r| r.starts_with('/'))
}

fn unescaped(part: &str) -> String {
    part.replace("~1", "/").replace("~0", "~")
}

fn escaped(part: &str) -> String {
    part.replace('~', "~0").replace('/', "~1")
}

/// A list index as a pointer writes it: digits, no leading zero.
fn index(part: &str) -> Option<usize> {
    let plain = part == "0" || !part.starts_with('0');
    (plain && part.bytes().all(|b| b.is_ascii_digit()))
        .then(|| part.parse().ok())
        .flatten()
}

/// Makes every edit, or says why not. `config` is left half done on a
/// refusal: give it a copy.
pub fn apply(config: &mut Value, edits: &[Edit]) -> Result<Vec<Made>, Refused> {
    for (i, a) in edits.iter().enumerate() {
        for b in &edits[i + 1..] {
            if under(&a.at, &b.at) || under(&b.at, &a.at) {
                return Err(Refused::Bad(format!(
                    "{} and {} overlap: send one edit for that part",
                    a.at, b.at
                )));
            }
        }
    }
    let mut made = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        let none = || {
            Refused::Bad(format!(
                "there is nothing to hold {} in this config: read it and name the place as it is",
                e.at
            ))
        };
        let (parent, last) = e.at.rsplit_once('/').ok_or_else(none)?;
        let there = config.pointer(&e.at);
        if let Some(was) = &e.was
            && there != Some(was)
        {
            return Err(Refused::Differs(e.at.clone()));
        }
        let held = config.pointer_mut(parent).ok_or_else(none)?;
        let one = match (held, &e.value) {
            (Value::Object(m), Some(v)) => {
                let key = unescaped(last);
                let old = m.insert(key, v.clone());
                Made {
                    before: old.map(|_| e.at.clone()),
                    after: Some(e.at.clone()),
                    scope: e.at.clone(),
                }
            }
            (Value::Object(m), None) => {
                m.remove(&unescaped(last)).ok_or_else(none)?;
                Made {
                    before: Some(e.at.clone()),
                    after: None,
                    scope: e.at.clone(),
                }
            }
            (Value::Array(a), Some(v)) if last == "-" => {
                let at = format!("{parent}/{}", escaped(&a.len().to_string()));
                a.push(v.clone());
                Made {
                    before: None,
                    after: Some(at.clone()),
                    scope: at,
                }
            }
            (Value::Array(a), Some(v)) => {
                let slot = index(last).and_then(|n| a.get_mut(n)).ok_or_else(none)?;
                *slot = v.clone();
                Made {
                    before: Some(e.at.clone()),
                    after: Some(e.at.clone()),
                    scope: e.at.clone(),
                }
            }
            (Value::Array(a), None) => {
                // the entries after it move up: nothing else may name one
                if edits
                    .iter()
                    .enumerate()
                    .any(|(j, o)| j != i && under(&o.at, parent))
                {
                    return Err(Refused::Bad(format!(
                        "{} removes from a list, which moves the entries after it: edit that list in one edit at a time",
                        e.at
                    )));
                }
                let n = index(last).filter(|n| *n < a.len()).ok_or_else(none)?;
                a.remove(n);
                Made {
                    before: Some(e.at.clone()),
                    after: None,
                    scope: parent.to_owned(),
                }
            }
            _ => return Err(none()),
        };
        made.push(one);
    }
    Ok(made)
}

/// The places where `a` and `b` differ.
pub fn differs(a: &Value, b: &Value) -> Vec<String> {
    fn walk(a: &Value, b: &Value, at: &str, out: &mut Vec<String>) {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                    let at = format!("{at}/{}", escaped(k));
                    match (x.get(k), y.get(k)) {
                        (Some(a), Some(b)) => walk(a, b, &at, out),
                        _ => out.push(at),
                    }
                }
            }
            (Value::Array(x), Value::Array(y)) => {
                for n in 0..x.len().max(y.len()) {
                    let at = format!("{at}/{n}");
                    match (x.get(n), y.get(n)) {
                        (Some(a), Some(b)) => walk(a, b, &at, out),
                        _ => out.push(at),
                    }
                }
            }
            _ if a != b => out.push(at.to_owned()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(a, b, "", &mut out);
    out
}

/// The places changed from `old` to `new` that no edit named.
pub fn outside(old: &Value, new: &Value, made: &[Made]) -> Vec<String> {
    let mut all = differs(old, new);
    all.retain(|p| !made.iter().any(|m| under(p, &m.scope)));
    all
}

/// Names that say a config has to do with power equipment (RL-60). Looked
/// for anywhere in it, so a threshold in a trigger counts as well as a
/// switched charger.
const POWER: &[&str] = &[
    "batter",
    "bms",
    "charg",
    "eco-worthy",
    "eco_worthy",
    "ecoflow",
    "ecoworthy",
    "eg4",
    "generator",
    "inverter",
    "jbd",
    "mppt",
    "shunt",
    "sok",
    "solar",
];

/// Calls that act through an address, a register or a command line, so what
/// they act on cannot be told from any name.
const CANNOT_TELL: &[&str] = &["modbus", "mqtt.publish", "rest_command", "shell_command"];

/// Targets that hide what is acted on behind an id.
const BY_ID: &[&str] = &["device_id", "area_id", "floor_id", "label_id"];

/// The guard goes by names, over the whole text in lower case: a power word
/// or a call in [`CANNOT_TELL`] anywhere, or a target by id.
fn power_in(text: &str) -> Option<String> {
    let text = text.to_lowercase();
    if let Some(w) = POWER.iter().find(|w| text.contains(*w)) {
        return Some(format!("it names power equipment ({w:?})"));
    }
    if let Some(w) = CANNOT_TELL.iter().find(|w| text.contains(*w)) {
        return Some(format!(
            "it uses {w}, so what it acts on cannot be told by name"
        ));
    }
    BY_ID
        .iter()
        .find(|k| text.contains(&format!("\"{k}\":")))
        .map(|k| format!("it targets by {k}, so what it acts on cannot be told"))
}

/// Why this config takes no patch at all: its path, or what it holds before
/// or after, has to do with power equipment. No field is exempt: a
/// description or an alias can sit where it drives behaviour.
pub fn power_refusal(path: &str, old: &Value, new: &Value) -> Option<String> {
    let found = power_in(path)
        .or_else(|| power_in(&old.to_string()))
        .or_else(|| power_in(&new.to_string()))?;
    Some(format!(
        "patch changes nothing in this config, because {found}. A change to power equipment needs Flynn's own OK and a written safety case first (RL-60)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn edits(v: Value) -> Vec<Edit> {
        parse(json!({ "edits": v }).as_object().unwrap()).unwrap().0
    }

    fn config() -> Value {
        json!({"id": "1", "alias": "Fan", "triggers": [{"above": 40}],
            "actions": [{"data": {"value": 12}}, {"delay": 5}], "a/b": 1})
    }

    #[test]
    fn only_the_named_places_change() {
        let old = config();
        let mut new = old.clone();
        let made = apply(
            &mut new,
            &edits(json!([
                {"at": "/actions/0/data/value", "value": 14, "was": 12},
                {"at": "/triggers/-", "value": {"below": 5}},
                {"at": "/a~1b", "value": 2},
                {"at": "/mode", "value": "single"},
                {"at": "/alias", "remove": true}
            ])),
        )
        .unwrap();
        assert_eq!(new["actions"][0]["data"]["value"], 14);
        assert_eq!(new["triggers"][1]["below"], 5);
        assert_eq!(new["a/b"], 2);
        assert!(new.get("alias").is_none());
        assert_eq!(made[1].at(), "/triggers/1");
        assert_eq!(made[3].before, None);
        assert!(outside(&old, &new, &made).is_empty());
        let mut other = new.clone();
        other["actions"][1]["delay"] = json!(6);
        assert_eq!(outside(&old, &other, &made), vec!["/actions/1/delay"]);
    }

    #[test]
    fn a_power_config_takes_no_patch_at_all() {
        let old = json!({"alias": "Charge at noon", "description": "noon",
            "variables": {"description": "sensor.pack"},
            "triggers": [{"entity_id": "sensor.pack_battery", "below": 30, "alias": "low",
                "event_data": {"description": "d"}}],
            "actions": [{"service_data": {"alias": "a"}},
                {"action": "notify.phone", "data": {"message": "on", "title": "t"}}]});
        for at in [
            "/variables/description",
            "/triggers/0/event_data/description",
            "/actions/0/service_data/alias",
            "/alias",
            "/description",
            "/triggers/0/alias",
            "/triggers/0/below",
            "/actions/1/data/message",
            "/actions/1/data/title",
        ] {
            let mut new = old.clone();
            apply(&mut new, &edits(json!([{"at": at, "value": "x"}]))).unwrap();
            let why = power_refusal("/api/config/automation/config/1", &old, &new);
            assert!(why.is_some(), "{at}");
        }
    }

    #[test]
    fn the_guard_reads_names_calls_ids_and_the_path() {
        let refused = |path: &str, v: Value| power_refusal(path, &v, &v).is_some();
        let path = "/api/config/script/config/1";
        for v in [
            json!({"sequence": [{"action": "modbus.write_register"}]}),
            json!({"sequence": [{"action": "rest_command.go"}]}),
            json!({"sequence": [{"service": "shell_command.go"}]}),
            json!({"sequence": [{"action": "mqtt.publish"}]}),
            json!({"actions": [{"device_id": "abc", "delay": 1}]}),
            json!({"alias": "EcoFlow evening"}),
        ] {
            assert!(refused(path, v.clone()), "{v}");
        }
        assert!(refused(
            "/api/config/script/config/inverter_off",
            json!({"alias": "Off"})
        ));
        assert!(!refused(path, config()));
        // a change that brings power equipment in is refused too
        let new = json!({"alias": "solar"});
        assert!(power_refusal(path, &config(), &new).is_some());
    }

    #[test]
    fn a_wrong_belief_or_place_changes_nothing() {
        let run = |v: Value| apply(&mut config(), &edits(v)).unwrap_err();
        assert_eq!(
            run(json!([{"at": "/actions/0/data/value", "value": 14, "was": 13}])),
            Refused::Differs("/actions/0/data/value".into())
        );
        for bad in [
            json!([{"at": "/actions/7", "value": 1}]),
            json!([{"at": "/actions/01", "value": 1}]),
            json!([{"at": "/nothing/here", "value": 1}]),
            json!([{"at": "/actions/0", "value": 1}, {"at": "/actions/0/data", "value": 2}]),
            json!([{"at": "/actions/0", "remove": true}, {"at": "/actions/1/delay", "value": 2}]),
        ] {
            assert!(matches!(run(bad.clone()), Refused::Bad(_)), "{bad}");
        }
        let dry = |v: Value| parse(v.as_object().unwrap()).unwrap().1;
        assert!(dry(json!({"edits": [{"at": "/alias", "value": 1}]})));
        assert!(!dry(
            json!({"edits": [{"at": "/alias", "value": 1}], "dry_run": false})
        ));
        for bad in [
            json!({}),
            json!({"edits": []}),
            json!({"edits": [{"at": "alias", "value": 1}]}),
            json!({"edits": [{"at": "/id", "value": "2"}]}),
            json!({"edits": [{"at": "/alias"}]}),
            json!({"edits": [{"at": "/alias", "value": 1}], "extra": 1}),
        ] {
            assert!(parse(bad.as_object().unwrap()).is_err(), "{bad}");
        }
    }
}
