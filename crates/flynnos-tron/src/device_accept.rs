//! Accepting a waiting device (HydraP0id, FT-746): the ops, in one place.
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
    let is = |it: &ItemState, w: &str| {
        display(it.id).eq_ignore_ascii_case(w) || text(it, "name").eq_ignore_ascii_case(w)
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
            if let Some(t) = all
                .iter()
                .find(|it| it.id != new.id && is(it, text(new, "name")))
            {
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
