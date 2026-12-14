//! Flynn's devices for the Portal (FT-745): the daemon's side of
//! `GET /api/v1/devices`.
//!
//! The list is the `device` items that are not closed, voided or retired, in
//! id order. Whether one is up is only read from what the service's own look
//! already found ([`Reach::seen`], refreshed every two minutes by the
//! `device-look` thread): this never contacts a device, so the answer is at
//! once and a page that asks often costs nothing. `up` is `null` when it was
//! not looked at yet or the look is older than three rounds (`checked_ms` says when), and always so when the service has no way to reach
//! devices (`reach: false`). A device still `waiting` has said everything
//! about itself unchecked, so its row carries those words under
//! `says_about_itself` and nothing is trusted from it.
//!
//! The last commands are the ledger's own records (the same ones the `device`
//! tool's job numbers come from), newest first, the command text and the
//! reason masked again with the tool's masker. Never sent: `host_keys`, key
//! paths, or what a command printed (that is never kept).

use crate::devices::LOOK_EVERY_S;
use flynnos_devices::reach::Reach;
use flynnos_items::ids::display;
use flynnos_items::model::ItemState;
use flynnos_portal_api::DeviceSource;
use flynnos_tron::Tron;
use flynnos_tron::interim::reach::job_id;
use serde_json::{Value, json};
use std::sync::Arc;

/// The most commands shown for one device.
const JOBS_SHOWN: usize = 8;
/// The longest command text sent, in characters.
const COMMAND_SHOWN: usize = 500;

pub struct StoreDevices<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    reach: Option<Arc<Reach>>,
}

impl<S: disc::Store> StoreDevices<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>, reach: Option<Arc<Reach>>) -> Self {
        StoreDevices { tron, reach }
    }
}

/// Text a device wrote about itself, made safe to show: no control or hidden
/// direction characters (a line break stays when `lines` is set), and cut to
/// `max` characters.
fn tame(s: &str, max: usize, lines: bool) -> String {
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

/// The fingerprints of a record's host keys, as `ssh-keygen -l` prints them.
fn prints(it: &ItemState) -> Vec<String> {
    texts(it, "host_keys")
        .iter()
        .filter_map(|k| flynnos_devices::fingerprint::of(k))
        .collect()
}

fn text<'a>(it: &'a ItemState, f: &str) -> &'a str {
    it.fields.get(f).and_then(Value::as_str).unwrap_or("")
}

fn texts(it: &ItemState, f: &str) -> Vec<String> {
    it.fields
        .get(f)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_owned))
        .collect()
}

impl<S: disc::Store + Send + Sync + 'static> DeviceSource for StoreDevices<S>
where
    S::Error: std::fmt::Debug,
{
    fn view(&self) -> Value {
        let reader = self.tron.reader();
        let mut items: Vec<ItemState> = reader.read(|v, _| {
            v.items
                .values()
                .filter(|it| {
                    it.kind == flynnos_records::kinds::DEVICE
                        && it.closed.is_none()
                        && !it.voided
                        && text(it, "state") != "retired"
                })
                .cloned()
                .collect()
        });
        items.sort_by_key(|it| it.id);
        let hide = self.reach.as_ref().map(|r| r.masker());
        let mask = |s: &str| hide.as_ref().map_or_else(|| s.to_owned(), |m| m.text(s));
        let now = reader.now_ms();
        // a look older than three rounds says nothing about now
        let stale_ms = i64::try_from(3 * LOOK_EVERY_S * 1000).unwrap_or(i64::MAX);
        let ready_ids: Vec<String> = items
            .iter()
            .filter(|it| text(it, "state") == "ready")
            .map(|it| display(it.id))
            .collect();
        let mut jobs_of = self.tron.device_jobs_of(&ready_ids, JOBS_SHOWN);
        let devices: Vec<Value> = items
            .iter()
            .map(|it| {
                let id = display(it.id);
                if text(it, "state") != "ready" {
                    // not accepted: anybody on the home network can have written
                    // all of it, so it is only ever under says_about_itself
                    return json!({"id": id, "state": "waiting", "asked_ms": it.created.t,
                        "v": flynnos_items::engine::version_token(it.version),
                        "says_about_itself": {"name": tame(text(it, "name"), 120, false),
                            "job": tame(text(it, "job"), 200, false),
                            "system": tame(text(it, "system"), 80, false),
                            "addresses": texts(it, "addresses").iter().take(8)
                                .map(|a| tame(a, 253, false)).collect::<Vec<_>>(),
                            "login": tame(text(it, "login"), 32, false),
                            "port": it.fields.get("port").and_then(Value::as_u64),
                            "tags": texts(it, "tags").iter().take(20)
                                .map(|a| tame(a, 40, false)).collect::<Vec<_>>(),
                            "host_key_fingerprints": prints(it),
                            "notes": tame(text(it, "notes"), 4096, true)}});
                }
                let jobs: Vec<Value> = jobs_of
                    .remove(&id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(no, j)| {
                        json!({"job": job_id(no), "by": j.by, "at_ms": j.started_ms,
                            "why": mask(&j.why), "state": j.state, "ok": j.ok,
                            "summary": j.summary.as_deref().map(&mask),
                            "command": mask(&j.command).chars().take(COMMAND_SHOWN).collect::<String>()})
                    })
                    .collect();
                let seen = self.reach.as_ref().and_then(|r| r.seen(&id));
                let fresh = seen.as_ref().filter(|s| now - s.at_ms <= stale_ms);
                json!({
                    "id": id, "state": "ready",
                    "v": flynnos_items::engine::version_token(it.version),
                    "host_key_fingerprints": prints(it),
                    "name": text(it, "name"), "job": text(it, "job"),
                    "system": text(it, "system"), "notes": mask(text(it, "notes")),
                    "addresses": texts(it, "addresses"),
                    "port": it.fields.get("port").and_then(Value::as_u64).unwrap_or(22),
                    "login": match text(it, "login") { "" => "claude", l => l },
                    "tags": texts(it, "tags"),
                    "up": fresh.map(|s| s.up),
                    "checked_ms": seen.as_ref().map(|s| s.at_ms),
                    "last_used_ms": jobs.first().map(|j| j["at_ms"].clone()),
                    "jobs": jobs,
                })
            })
            .collect();
        json!({"at_ms": now, "reach": self.reach.is_some(), "devices": devices})
    }
}

#[cfg(test)]
mod tests {
    use super::tame;

    #[test]
    fn what_a_device_wrote_has_no_control_or_direction_characters_and_is_cut() {
        assert_eq!(tame("ben\u{202E}ch\u{0007}\u{200B}", 10, false), "bench");
        assert_eq!(tame("a\nb", 10, false), "ab");
        assert_eq!(tame("a\nb", 10, true), "a\nb");
        assert_eq!(tame("abcdef", 3, false), "abc");
    }
}
