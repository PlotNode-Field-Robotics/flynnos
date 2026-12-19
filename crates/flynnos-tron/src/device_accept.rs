//! Accepting a waiting device (HydraP0id, FT-747): the ops, in one place.
//!
//! A new device asks to join with the state `waiting`; Flynn's yes makes it
//! `ready`. He says yes in the Portal behind a passkey check
//! ([`crate::step_up`]); a chat cannot (FT-1023: the MCP `device` tool's
//! `do accept` is refused, RL-55). The write is built here. With `replaces`, the waiting record is
//! the same device set up again: the older record takes over its identity and
//! address and keeps its name, notes and history, and the new record is voided.

use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use serde_json::{Value, json};

/// The kind of a device item.
const DEVICE: &str = "device";

/// What a re-set-up device hands to the record that stays.
pub const COPIED: [&str; 9] = [
    "addresses",
    "host_keys",
    "login",
    "system",
    "port",
    "job",
    "reach",
    "screen_pin",
    "ha_entity",
];

fn text<'a>(it: &'a ItemState, f: &str) -> &'a str {
    it.fields.get(f).and_then(Value::as_str).unwrap_or("")
}

/// Does this read as a device id (`DV-3`)? Then it names an id and never a name.
pub fn looks_like_id(s: &str) -> bool {
    let s = s.trim();
    s.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("DV-"))
        && s.len() > 3
        && s[3..].bytes().all(|c| c.is_ascii_digit())
}

/// What the Portal shows of a device's own words, and no more: the one list
/// the view and the accept check both read, so they cannot drift.
pub mod shown {
    /// Longest name, job, system, login and address, in characters.
    pub const NAME: usize = 120;
    pub const JOB: usize = 200;
    pub const SYSTEM: usize = 80;
    pub const LOGIN: usize = 32;
    /// A screen's pin (SHA-256 hex) and its Home Assistant media player.
    pub const PIN: usize = 64;
    pub const ENTITY: usize = 120;
    pub const ADDRESS: usize = 253;
    /// How many addresses, and tags, and how long a tag.
    pub const ADDRESSES: usize = 8;
    pub const TAGS: usize = 20;
    pub const TAG: usize = 40;
    pub const NOTES: usize = 4096;

    /// Text made safe to show: no control or hidden direction characters (a
    /// line break stays when `lines` is set), and cut to `max` characters.
    pub fn tame(s: &str, max: usize, lines: bool) -> String {
        s.chars()
            .filter(|c| {
                if *c == '\n' && lines {
                    return true;
                }
                !c.is_control()
                    && !matches!(*c,
                        '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
                        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
            })
            .take(max)
            .collect()
    }
}

/// The same name, in any case, cleaned as the page shows it and with the
/// edges trimmed: the one rule the Portal page and the server both use.
pub fn same_name(a: &str, b: &str) -> bool {
    let clean = |s: &str| shown::tame(s, usize::MAX, false).trim().to_owned();
    let (a, b) = (clean(a), clean(b));
    !a.is_empty() && a.eq_ignore_ascii_case(&b)
}

/// You can only approve what you were fully shown. `Err` says plainly what
/// the page would have hidden or changed: a host key that is no key, text that
/// is longer than the page shows, more addresses than it lists, or text that
/// cleaning would alter.
pub fn fully_shown(it: &ItemState) -> Result<(), String> {
    fields_fully_shown(&it.fields)
}

/// A host key line is pinned into known_hosts as it is, so it is exactly two
/// or three words split by single spaces, with no control or hidden character
/// (a line break would pin a second, unseen key).
fn one_entry(k: &str) -> bool {
    let words = k.split(' ').count();
    (2..=3).contains(&words)
        && k.split(' ').all(|w| !w.is_empty())
        && shown::tame(k, usize::MAX, false) == k
}

/// [`fully_shown`] on a record's fields.
pub fn fields_fully_shown(fields: &flynnos_items::model::FieldMap) -> Result<(), String> {
    let again = "run the setup line on the device again";
    let one = |f: &str, max: usize| -> Result<(), String> {
        let s = fields.get(f).and_then(Value::as_str).unwrap_or("");
        (shown::tame(s, max, false) == s)
            .then_some(())
            .ok_or_else(|| format!("its {f} is more than the page shows; {again}"))
    };
    one("name", shown::NAME)?;
    one("job", shown::JOB)?;
    one("system", shown::SYSTEM)?;
    one("login", shown::LOGIN)?;
    one("screen_pin", shown::PIN)?;
    one("ha_entity", shown::ENTITY)?;
    let field = |f: &str| fields.get(f).and_then(Value::as_str).unwrap_or("");
    if field("reach") == "screen" && field("screen_pin").is_empty() {
        return Err("it is a screen with no TLS pin to check it by; pair it again".to_owned());
    }
    if field("reach") == "screen" && field("ha_entity").is_empty() {
        return Err(
            "it is a screen with no Home Assistant player to wake it by; pair it again".to_owned(),
        );
    }
    let list = |f: &str| -> Vec<&str> {
        fields
            .get(f)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    };
    let addrs = list("addresses");
    let raw = fields
        .get("addresses")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if raw > shown::ADDRESSES
        || addrs.len() != raw
        || addrs
            .iter()
            .any(|a| shown::tame(a, shown::ADDRESS, false) != *a)
    {
        return Err(format!(
            "its addresses are more than the page shows; {again}"
        ));
    }
    let keys = list("host_keys");
    let raw = fields
        .get("host_keys")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if keys.len() != raw
        || keys
            .iter()
            .any(|k| !one_entry(k) || flynnos_devices::fingerprint::of(k).is_none())
    {
        return Err(format!("a host key is not a key; {again}"));
    }
    Ok(())
}

/// `ssh` or `screen`; a device that names no reach is reached over SSH.
pub fn reach_of(it: &ItemState) -> &str {
    match text(it, "reach") {
        "" => "ssh",
        r => r,
    }
}

/// The device name, trimmed.
pub fn name_of(it: &ItemState) -> &str {
    text(it, "name").trim()
}

/// Is another listed device (any state but retired) called the same as `new`?
pub fn name_taken<'a>(v: &'a View, new: &ItemState) -> Option<&'a ItemState> {
    v.items
        .values()
        .find(|it| listed(it) && it.id != new.id && same_name(text(it, "name"), text(new, "name")))
}

/// On the list: not closed, not voided, not retired.
pub fn listed(it: &ItemState) -> bool {
    it.kind == DEVICE && it.closed.is_none() && !it.voided && text(it, "state") != "retired"
}

/// The `set` of the record that stays, from the new record's fields.
pub fn replaces_set(new: &ItemState) -> Value {
    let mut set = json!({"state": "ready"});
    for k in COPIED {
        if let Some(x) = new.fields.get(k) {
            set[k] = x.clone();
        }
    }
    set
}

/// The ops that accept the waiting device `want` (an id or a name), and the
/// id of the device that is ready afterwards. `Err` is a code (`not_found`,
/// `conflict`) and a plain message.
pub fn accept_ops(
    v: &View,
    want: &str,
    replaces: Option<&str>,
) -> Result<(String, Value), (&'static str, String)> {
    let all: Vec<&ItemState> = v.items.values().filter(|it| listed(it)).collect();
    // something that reads as an id matches ids only, never a name
    let is = |it: &ItemState, w: &str| {
        if looks_like_id(w) {
            display(it.id).eq_ignore_ascii_case(w.trim())
        } else {
            same_name(text(it, "name"), w)
        }
    };
    let hits: Vec<&&ItemState> = all
        .iter()
        .filter(|it| is(it, want) && text(it, "state") == "waiting")
        .collect();
    let new = match hits[..] {
        [one] => one,
        [] => return Err(("not_found", format!("no waiting device {want:?}"))),
        _ => {
            return Err((
                "conflict",
                format!(
                    "{} waiting devices are called that; give the id",
                    hits.len()
                ),
            ));
        }
    };
    if let Err(m) = fully_shown(new) {
        return Err(("conflict", m));
    }
    let id = |it: &ItemState| display(it.id);
    let ver = |it: &ItemState| flynnos_items::engine::version_token(it.version);
    match replaces {
        None => {
            if let Some(t) = name_taken(v, new) {
                return Err((
                    "conflict",
                    format!(
                        "{} has the same name. The same device, set up again: accept {} with replaces {}. Another device: rename {} first",
                        id(t),
                        id(new),
                        id(t),
                        id(new)
                    ),
                ));
            }
            Ok((
                id(new),
                json!([{"op": "update", "id": id(new), "expected_version": ver(new),
                    "set": {"state": "ready"}}]),
            ))
        }
        Some(o) => {
            let Some(o) = all.iter().find(|it| it.id != new.id && is(it, o)) else {
                return Err(("not_found", format!("no device {o:?} to replace")));
            };
            if reach_of(o) != reach_of(new) {
                return Err((
                    "conflict",
                    format!(
                        "{} is reached by {} and {} by {}: not the same device set up again. Rename {} and accept it on its own",
                        id(o),
                        reach_of(o),
                        id(new),
                        reach_of(new),
                        id(new)
                    ),
                ));
            }
            Ok((
                id(o),
                json!([
                    {"op": "update", "id": id(o), "expected_version": ver(o), "set": replaces_set(new)},
                    {"op": "void", "id": id(new), "expected_version": ver(new),
                        "reason": format!("the same device as {}, set up again", id(o))}
                ]),
            ))
        }
    }
}

/// Is every record an accept's ops name still at the version the ops were
/// planned against? A plan only conflicts on the fields it writes, so the
/// Portal asks this again at apply: what Flynn's passkey approved is what is
/// there, not that with something changed beside it.
pub fn versions_current(schema: &dyn flynnos_items::schema::Schema, v: &View, ops: &Value) -> bool {
    ops.as_array().is_some_and(|list| {
        list.iter().all(|op| {
            let now = op["id"]
                .as_str()
                .and_then(|id| flynnos_items::plan::parse_id(schema, id).ok())
                .and_then(|id| v.items.get(&id))
                .map(|it| flynnos_items::engine::version_token(it.version));
            now.is_some() && now.as_deref() == op["expected_version"].as_str()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::fields_fully_shown;
    use serde_json::{Value, json};

    const KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEes/YKi+hfQyEN1HK0vQtAc8a8kroYoi40mxRvsWM1s";

    const KEY2: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINz+OM1EG/9vz8eeaDVf2WEmVEWQ2Ts4vcmuwQ0XO5Pl";

    fn ok(v: Value) -> Result<(), String> {
        fields_fully_shown(&v.as_object().unwrap().clone().into_iter().collect())
    }

    #[test]
    fn only_what_the_page_shows_in_full_can_be_approved() {
        let nine: Vec<String> = (1..=9).map(|n| format!("192.0.2.{n}")).collect();
        let eight = &nine[..8];
        assert!(ok(json!({"name": "bench", "addresses": eight, "host_keys": [KEY]})).is_ok());
        let pin = "0123456789abcdef".repeat(4);
        assert!(
            ok(json!({"name": "TV", "reach": "screen", "screen_pin": pin,
            "ha_entity": "media_player.fire_tv_1", "addresses": ["192.0.2.7"]}))
            .is_ok()
        );
        for bad in [
            json!({"name": "bench", "addresses": nine}),
            json!({"name": "bench", "addresses": [format!("{}.example", "a".repeat(250))]}),
            json!({"name": "bench", "host_keys": [KEY, "ssh-ed25519 AAAASyntheticOnly"]}),
            json!({"name": "bench", "host_keys": [format!("{KEY}\n{KEY2}")]}),
            json!({"name": "bench", "host_keys": [format!("{KEY}\t{KEY2}")]}),
            json!({"name": "bench", "host_keys": [format!("{KEY} a b")]}),
            json!({"name": "bench", "host_keys": [format!("{KEY}\u{202E}")]}),
            json!({"name": "bench", "host_keys": [KEY, "ssh-rsa AAAAC3NzaC1lZDI1NTE5AAAAIEes/YKi+hfQyEN1HK0vQtAc8a8kroYoi40mxRvsWM1s"]}),
            json!({"name": "x".repeat(121)}),
            json!({"name": "bench", "job": "x".repeat(201)}),
            json!({"name": "bench", "system": "x".repeat(81)}),
            json!({"name": "bench", "login": "x".repeat(33)}),
            json!({"name": "ben\u{202E}ch"}),
            json!({"name": "TV", "reach": "screen"}),
            json!({"name": "TV", "reach": "screen", "screen_pin": "0123456789abcdef".repeat(4)}),
            json!({"name": "bench", "job": "a\u{7}b"}),
        ] {
            let m = ok(bad.clone()).unwrap_err();
            assert!(
                m.contains("run the setup line") || m.contains("pair it again"),
                "{bad}: {m}"
            );
        }
    }
}
