//! Accepting a waiting device (HydraP0id, FT-747): the ops, in one place.
//!
//! A new device asks to join with the state `waiting`; Flynn's yes makes it
//! `ready`. He says yes in a chat (the MCP `device` tool, `do accept`) or in
//! the Portal behind a passkey check ([`crate::step_up`]); both build the
//! write here, so they cannot differ. With `replaces`, the waiting record is
//! the same device set up again: the older record takes over its identity and
//! address and keeps its name, notes and history, and the new record is voided.

use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use serde_json::{Value, json};

/// The kind of a device item.
const DEVICE: &str = "device";

/// What a re-set-up device hands to the record that stays.
pub const COPIED: [&str; 6] = ["addresses", "host_keys", "login", "system", "port", "job"];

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

/// The same name, in any case and with the edges trimmed: the one rule the
/// Portal page and the server both use.
pub fn same_name(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim())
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
