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
//!
//! A ready device also carries `codex`: the Codex articles linked to it
//! (FT-869), as `{id, title}` in id order. A link counts when its type is
//! `relates`, `about` or `references`, in either direction (article to device
//! or device to article); a voided article is left out.

use crate::devices::LOOK_EVERY_S;
use flynnos_assets::computed::ref_id;
use flynnos_assets::kinds::{ASSET, ASSET_PREFIX};
use flynnos_devices::reach::{Reach, Verdict};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_portal_api::DeviceSource;
use flynnos_tron::Tron;
use flynnos_tron::interim::reach::job_id;
use serde_json::{Value, json};
use std::sync::Arc;

/// The most commands shown for one device.
const JOBS_SHOWN: usize = 8;
/// The longest command text sent, in characters.
const COMMAND_SHOWN: usize = 500;
/// The longest Codex article title sent, in characters.
const TITLE_SHOWN: usize = 120;
/// The link types that tie a Codex article to a device, either way round.
const CODEX_LINKS: [&str; 3] = ["relates", "about", "references"];

/// The Codex articles linked to device `id` (see the module note), as
/// `{id, title}` in id order.
fn codex_of(v: &flynnos_items::model::View, id: u64) -> Vec<Value> {
    let ours = |ty: &str| CODEX_LINKS.contains(&ty);
    let out = v.items.get(&id).into_iter().flat_map(|it| {
        it.links
            .iter()
            .filter(|l| ours(&l.ty))
            .map(|l| l.to)
            .collect::<Vec<_>>()
    });
    let inbound = v
        .inbound
        .get(&id)
        .into_iter()
        .flatten()
        .filter(|(ty, _)| ours(ty))
        .map(|(_, from)| *from);
    let mut ids: Vec<u64> = out
        .chain(inbound)
        .filter(|a| {
            v.items
                .get(a)
                .is_some_and(|it| it.kind == "article" && !it.voided)
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .map(|a| {
            json!({"id": display(a),
                "title": v.items.get(&a).map_or_else(String::new, |it| tame(text(it, "title"), TITLE_SHOWN, false))})
        })
        .collect()
}

/// The asset a device record says it is (its `asset` field, FT-2012), as
/// `{id, title, closed}`; null when it names none that is there.
pub(crate) fn asset_of(v: &View, it: &ItemState) -> Value {
    let named = text(it, "asset");
    ref_id(named, ASSET_PREFIX)
        .and_then(|n| v.items.get(&n))
        .filter(|a| a.kind == ASSET && !a.voided)
        .map_or(Value::Null, |a| {
            json!({"id": named, "title": tame(text(a, "name"), TITLE_SHOWN, false),
                "closed": a.closed.is_some()})
        })
}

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

use flynnos_tron::device_accept::shown::{self, tame};

/// The fingerprints of a record's host keys, as `ssh-keygen -l` prints them.
fn prints(it: &ItemState) -> Vec<String> {
    texts(it, "host_keys")
        .iter()
        .filter_map(|k| flynnos_devices::fingerprint::of(k))
        .collect()
}

fn addresses(it: &ItemState) -> Vec<String> {
    texts(it, "addresses")
        .iter()
        .take(shown::ADDRESSES)
        .map(|a| tame(a, shown::ADDRESS, false))
        .collect()
}

fn tags(it: &ItemState) -> Vec<String> {
    texts(it, "tags")
        .iter()
        .take(shown::TAGS)
        .map(|a| tame(a, shown::TAG, false))
        .collect()
}

/// `ssh` or `screen` (a TV with the FlynnOS app, FT-756).
fn reach_of(it: &ItemState) -> &'static str {
    if text(it, "reach") == "screen" {
        "screen"
    } else {
        "ssh"
    }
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
        type ById<T> = std::collections::BTreeMap<u64, T>;
        let (mut items, mut codex, mut assets): (Vec<ItemState>, ById<Vec<Value>>, ById<Value>) =
            reader.read(|v, _| {
                let items: Vec<ItemState> = v
                    .items
                    .values()
                    .filter(|it| {
                        it.kind == flynnos_records::kinds::DEVICE
                            && it.closed.is_none()
                            && !it.voided
                            && text(it, "state") != "retired"
                    })
                    .cloned()
                    .collect();
                let codex = items.iter().map(|it| (it.id, codex_of(v, it.id))).collect();
                let assets = items.iter().map(|it| (it.id, asset_of(v, it))).collect();
                (items, codex, assets)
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
                        "says_about_itself": {"name": tame(text(it, "name"), shown::NAME, false),
                            "job": tame(text(it, "job"), shown::JOB, false),
                            "system": tame(text(it, "system"), shown::SYSTEM, false),
                            "addresses": addresses(it),
                            "login": tame(text(it, "login"), shown::LOGIN, false),
                            "port": it.fields.get("port").and_then(Value::as_u64),
                            "tags": tags(it),
                            "host_key_fingerprints": prints(it),
                            "reach": reach_of(it),
                            "screen_pin": tame(text(it, "screen_pin"), shown::PIN, false),
                            "ha_entity": tame(text(it, "ha_entity"), shown::ENTITY, false),
                            "notes": tame(text(it, "notes"), shown::NOTES, true)}});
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
                let always_on = it.fields.get("always_on") == Some(&Value::Bool(true));
                let down = always_on
                    && self
                        .reach
                        .as_ref()
                        .is_some_and(|r| r.down_since(&id, now).is_some());
                let login_silent = self
                    .reach
                    .as_ref()
                    .is_some_and(|r| r.verdict(&id, now) == Verdict::LoginSilent);
                json!({
                    "id": id, "state": "ready",
                    "v": flynnos_items::engine::version_token(it.version),
                    "host_key_fingerprints": prints(it),
                    "reach": reach_of(it),
                    "screen_pin": tame(text(it, "screen_pin"), shown::PIN, false),
                    "ha_entity": tame(text(it, "ha_entity"), shown::ENTITY, false),
                    "name": tame(text(it, "name"), shown::NAME, false),
                    "job": tame(text(it, "job"), shown::JOB, false),
                    "system": tame(text(it, "system"), shown::SYSTEM, false),
                    "notes": tame(&mask(text(it, "notes")), shown::NOTES, true),
                    "addresses": addresses(it),
                    "port": it.fields.get("port").and_then(Value::as_u64).unwrap_or(22),
                    "login": match tame(text(it, "login"), shown::LOGIN, false) {
                        l if l.is_empty() => "claude".to_owned(), l => l },
                    "tags": tags(it),
                    "up": fresh.map(|s| s.up || login_silent),
                    "login_silent": login_silent,
                    "always_on": always_on,
                    "down": down,
                    "checked_ms": seen.as_ref().map(|s| s.at_ms),
                    "last_used_ms": jobs.first().map(|j| j["at_ms"].clone()),
                    "jobs": jobs,
                    "codex": codex.remove(&it.id).unwrap_or_default(),
                    "asset": assets.remove(&it.id).unwrap_or_default(),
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
