//! `[ha_registry]`: Home Assistant's registries into FlynnOS (Portal stage 10,
//! FT-305 and FT-309).
//!
//! Two jobs, both reads of Home Assistant and writes to the ledger:
//!
//! - **Suggested links.** Each device in Home Assistant's registry that has no
//!   asset yet becomes an *unconfirmed* asset, made by `import_asset` with
//!   source `ha` (RL-71: an agent suggests, never creates quietly, and never
//!   confirms here). Flynn confirms or ignores in the swipe stack. The
//!   device's maker, model, name and firmware come across, the area goes in
//!   the notes, and the Home Assistant device id is kept in
//!   `external_ids.ha_device`, which is what makes a confirmed asset a link:
//!   [`device_links`] gives its Home Assistant device page.
//!   A device that already has an asset (confirmed, unconfirmed or ignored)
//!   is left alone, so an ignored suggestion does not come back.
//! - **Places import (F-050.2).** Home Assistant's floors and areas become
//!   places once: a floor is a place of type `area`, an area a `room` inside
//!   its floor. A place Flynn already has with the same name in the same
//!   spot is adopted rather than doubled. Every place the import made or
//!   adopted carries `ha_id`; the first one is marked last, and once it is
//!   marked the import never runs again, whatever order Home Assistant lists
//!   things in later and even if Flynn voids places (FT-1469), so after the
//!   first read FlynnOS is the source. A run that stopped half way is
//!   finished by the next one. Nothing is ever
//!   written to Home Assistant from here: see the PR for what the FlynnOS to
//!   Home Assistant half would need.
//!
//! All names are outside data (RL-52) and were cut and cleaned on the way in.

use crate::logging;
use flynnos_ha_read::registry::{self, Device, Registry};
use flynnos_ha_read::{Host, Level, Timing};
use flynnos_items::ids::display;
use flynnos_items::model::Event;
use flynnos_items::store::reasons_of;
use flynnos_platform::Shutdown;
use flynnos_tron::{ApplyErr, Done, Principal, Tron};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The agent name the sync writes as.
pub const AGENT: &str = "ha-registry";
/// The `import.source` of the assets it suggests.
pub const SOURCE: &str = "ha";
/// The text meter firmware goes on.
pub const METER_FIRMWARE: &str = "firmware";
/// Most new suggestions from one read, so the swipe stack is not flooded.
pub const MAX_NEW_PER_RUN: usize = 50;
/// The reason on the write that marks the first place: the import finished.
const IMPORT_DONE: &str = "Home Assistant places import finished";
/// The maker name of FlynnOS's own device in Home Assistant (its summary
/// sensors): never suggested as an asset.
const OWN_MAKER: &str = "FlynnOS";

/// What one sync did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub suggested: usize,
    /// Devices with an asset already, or FlynnOS's own, or over the cap.
    pub skipped: usize,
    pub places_created: usize,
    pub places_adopted: usize,
}

/// Writes through TRON as the `ha-registry` connector.
pub struct Syncer<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    who: Principal,
    keys: AtomicU64,
    tag: String,
}

/// One floor or area of the places import: name, parent floor id, mark, type,
/// and its own floor id when it is a floor.
type Step<'a> = (&'a str, Option<&'a str>, String, &'a str, Option<&'a str>);

/// The `ha_id` marks that voided places hold.
type Gone = BTreeSet<String>;

struct Placed {
    id: u64,
    name: String,
    parent: Option<u64>,
    ha_id: Option<String>,
    version: u32,
}

impl<S: disc::Store> Syncer<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>, session: &str) -> Syncer<S> {
        Syncer {
            tron,
            who: Principal::connector(AGENT, session),
            keys: AtomicU64::new(0),
            tag: session.to_owned(),
        }
    }

    fn run(&self, ops: Value) -> Result<flynnos_items::store::Committed, String> {
        let n = self.keys.fetch_add(1, Ordering::SeqCst);
        let key = format!("{AGENT}-{}-{n}", self.tag);
        let planned = self
            .tron
            .plan(&self.who, &ops, None)
            .map_err(|r| format!("refused: {:?}", r.problems))?;
        match self.tron.apply(&self.who, planned.n, &key) {
            Ok(Done::Applied(a)) => Ok(a.committed),
            Ok(_) => Err("already applied".into()),
            Err(ApplyErr::Failed { failure, .. }) => {
                Err(format!("{}: {}", failure.code, failure.message))
            }
            Err(e) => Err(format!("{e:?}")),
        }
    }

    /// Home Assistant device id -> the asset that has it, for every live
    /// asset in any review state.
    fn known_devices(&self) -> BTreeMap<String, u64> {
        self.tron.reader().read(|v, _| {
            let mut m = BTreeMap::new();
            for i in v.items.values().filter(|i| i.kind == "asset" && !i.voided) {
                let imported = i.fields.get("import").and_then(|m| {
                    (m["source"] == SOURCE).then(|| m["external_id"].as_str().map(str::to_owned))
                });
                if let Some(Some(id)) = imported {
                    m.insert(id, i.id);
                }
                if let Some(id) = i
                    .fields
                    .get("external_ids")
                    .and_then(|e| e["ha_device"].as_str())
                {
                    m.entry(id.to_owned()).or_insert(i.id);
                }
            }
            m
        })
    }

    fn places(&self) -> Vec<Placed> {
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == "place" && !i.voided)
                .map(|i| Placed {
                    id: i.id,
                    name: i
                        .fields
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    parent: i.parent,
                    ha_id: i
                        .fields
                        .get("ha_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    version: i.version,
                })
                .collect()
        })
    }

    fn voided_marks(&self) -> Gone {
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == "place" && i.voided)
                .filter_map(|i| i.fields.get("ha_id")?.as_str().map(str::to_owned))
                .collect()
        })
    }

    /// Did an import finish, ever? Voided places count, and Home Assistant
    /// may list another floor or area first by now (FT-1469). Any of:
    /// a place carries `first`, the mark of the first one in this read; a
    /// place the import made without a mark was marked later (only the first
    /// one is made so, also by imports before this check); or a write gave
    /// [`IMPORT_DONE`] (the first one was Flynn's own place, adopted).
    fn import_done(&self, first: &str) -> bool {
        self.tron.reader().read(|v, _| {
            v.items.values().filter(|i| i.kind == "place").any(|i| {
                if i.fields.get("ha_id").and_then(Value::as_str) == Some(first) {
                    return true;
                }
                let made_unmarked = i.history.first().is_some_and(|h| {
                    h.meta.agent == AGENT
                        && matches!(&h.ev, Event::Created { fields, .. } if !fields.contains_key("ha_id"))
                });
                i.history.iter().any(|h| {
                    h.meta.agent == AGENT
                        && matches!(&h.ev, Event::Patched { set, .. } if set.contains_key("ha_id"))
                        && (made_unmarked
                            || v.journal.get(&h.meta.rc).is_some_and(|j| {
                                reasons_of(&j.blob.parse(), i.id).iter().any(|r| r == IMPORT_DONE)
                            }))
                })
            })
        })
    }

    fn suggest(&self, d: &Device, reg: &Registry) -> Result<(), String> {
        let mut fields = json!({"name": d.name, "external_ids": {"ha_device": d.id}});
        if let Some(m) = &d.manufacturer {
            fields["make"] = json!(m);
        }
        if let Some(m) = &d.model {
            fields["model"] = json!(m);
        }
        let area = d
            .area_id
            .as_deref()
            .and_then(|a| reg.area(a))
            .map(|a| a.name.as_str());
        let mut notes = String::from("Suggested from Home Assistant's device registry.");
        if let Some(a) = area {
            notes.push_str(&format!(" Area there: {a}."));
        }
        fields["notes"] = json!(notes);
        if d.firmware.is_some() {
            fields["meter_defs"] =
                json!([{"name": METER_FIRMWARE, "unit": "text", "kind": "text"}]);
        }
        self.run(json!([{
            "op": "import_asset",
            "source": SOURCE,
            "external_id": d.id,
            "fields": fields,
        }]))?;
        if let (Some(fw), Some(asset)) = (&d.firmware, self.known_devices().get(&d.id)) {
            self.run(json!([{
                "op": "record_meter",
                "asset": display(*asset),
                "meter": METER_FIRMWARE,
                "value": fw,
                "source": {"type": SOURCE, "ref": d.id},
            }]))?;
        }
        Ok(())
    }

    fn import_places(&self, reg: &Registry, r: &mut Report) -> Result<(), String> {
        // The first floor or area (the first in the plan) is marked last, so
        // its mark means the whole import finished. A run that stopped half
        // way has no such mark: the next run reuses what carries a mark,
        // adopts the first one it made without, and writes what is missing.
        // (name, parent floor, mark, type, this one's floor id)
        let mut plan: Vec<Step<'_>> = Vec::new();
        for f in &reg.floors {
            plan.push((
                &f.name,
                None,
                format!("floor:{}", f.id),
                "area",
                Some(&f.id),
            ));
        }
        for a in &reg.areas {
            plan.push((
                &a.name,
                a.floor_id.as_deref(),
                format!("area:{}", a.id),
                "room",
                None,
            ));
        }
        let Some(first) = plan.first().map(|p| p.2.clone()) else {
            return Ok(());
        };
        if self.import_done(&first) {
            return Ok(());
        }
        let gone = self.voided_marks();
        let mut floor_place: BTreeMap<&str, u64> = BTreeMap::new();
        let mut first_id = None;
        for (i, (name, floor, mark, kind, own)) in plan.iter().enumerate() {
            let parent = floor.and_then(|f| floor_place.get(f)).copied();
            let Some(id) = self.place_for(name, parent, mark, kind, i == 0, &gone, r)? else {
                continue;
            };
            if i == 0 {
                first_id = Some(id);
            }
            if let Some(f) = own {
                floor_place.insert(f, id);
            }
        }
        if let Some(id) = first_id {
            self.mark_place(id, &first, Some(IMPORT_DONE))?;
        }
        Ok(())
    }

    fn mark_place(&self, id: u64, mark: &str, reason: Option<&str>) -> Result<(), String> {
        let Some(p) = self.places().into_iter().find(|p| p.id == id) else {
            return Ok(());
        };
        if p.ha_id.as_deref() == Some(mark) {
            return Ok(());
        }
        let mut op = json!({
            "op": "update", "id": display(p.id),
            "expected_version": format!("v:{}", p.version),
            "set": {"ha_id": mark},
        });
        if let Some(why) = reason {
            op["reason"] = json!(why);
        }
        self.run(json!([op]))?;
        Ok(())
    }

    /// Reuse the place this mark made, adopt Flynn's own place of this name
    /// in this spot, or make one. With `defer`, the mark is left for
    /// [`Self::mark_place`] (the first place of the plan). `None`: the place
    /// this mark made was voided, and it is not made again (FT-1719).
    #[allow(clippy::too_many_arguments)]
    fn place_for(
        &self,
        name: &str,
        parent: Option<u64>,
        mark: &str,
        kind: &str,
        defer: bool,
        gone: &Gone,
        r: &mut Report,
    ) -> Result<Option<u64>, String> {
        let all = self.places();
        if let Some(p) = all.iter().find(|p| p.ha_id.as_deref() == Some(mark)) {
            return Ok(Some(p.id));
        }
        let mine = all.iter().find(|p| {
            p.parent == parent && p.ha_id.is_none() && p.name.to_lowercase() == name.to_lowercase()
        });
        if let Some(p) = mine {
            if !defer {
                self.mark_place(p.id, mark, None)?;
            }
            r.places_adopted += 1;
            return Ok(Some(p.id));
        }
        if gone.contains(mark) {
            return Ok(None);
        }
        let mut fields = json!({"name": name, "type": kind});
        if !defer {
            fields["ha_id"] = json!(mark);
        }
        let mut op = json!({"op": "create", "kind": "place", "fields": fields});
        if let Some(p) = parent {
            op["parent"] = json!(display(p));
        }
        let c = self.run(json!([op]))?;
        let id = c
            .created
            .iter()
            .find(|(_, k)| k == "place")
            .map(|(id, _)| *id)
            .ok_or("the new place has no id")?;
        r.places_created += 1;
        Ok(Some(id))
    }

    /// Apply one registry read. A failed write stops the run; what was
    /// already written stays, and the next run carries on (suggestions skip
    /// devices that have an asset; the places import is finished by the next run
    /// and not repeated once its first place carries the mark).
    pub fn sync(&self, reg: &Registry, places: bool) -> Result<Report, String> {
        let mut r = Report::default();
        if places {
            self.import_places(reg, &mut r)?;
        }
        let known = self.known_devices();
        for d in &reg.devices {
            let own = d
                .manufacturer
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case(OWN_MAKER));
            if own || known.contains_key(&d.id) || r.suggested >= MAX_NEW_PER_RUN {
                r.skipped += 1;
                continue;
            }
            self.suggest(d, reg)?;
            r.suggested += 1;
        }
        Ok(r)
    }
}

/// The Home Assistant side of a confirmed link: for every confirmed asset
/// that holds a Home Assistant device id, the page of that device. Ignored
/// and unconfirmed assets give nothing (a suggestion is not yet a link).
pub fn device_links<S: disc::Store>(tron: &Tron<S>, host: &str, port: u16) -> Vec<Value>
where
    S::Error: std::fmt::Debug,
{
    tron.reader().read(|v, _| {
        v.items
            .values()
            .filter(|i| i.kind == "asset" && !i.voided)
            .filter(|i| i.fields.get("confirm").and_then(Value::as_str) == Some("confirmed"))
            .filter_map(|i| {
                let dev = i.fields.get("external_ids")?["ha_device"].as_str()?;
                let url = registry::device_page(host, port, dev)?;
                Some(json!({"asset": display(i.id), "ha_device": dev, "ha_page": url}))
            })
            .collect()
    })
}

struct DaemonHost {
    shutdown: Shutdown,
}

impl Host for DaemonHost {
    fn sleep(&self, d: Duration) -> bool {
        self.shutdown.sleep(d)
    }
    fn stopping(&self) -> bool {
        self.shutdown.is_requested()
    }
    fn now_ms(&self) -> i64 {
        crate::up::now_ms()
    }
    fn log(&self, level: Level, msg: &str) {
        match level {
            Level::Info => logging::info(msg, &[]),
            Level::Warn => logging::warn(msg, &[]),
            Level::Error => logging::error(msg, &[]),
        }
    }
}

/// Start the sync thread if `[ha_registry]` is enabled: read, apply, sleep.
pub fn start(rt: &crate::daemon::Runtime) -> Result<Vec<JoinHandle<()>>, String> {
    let cfg = rt.config.ha_registry.clone();
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let (Some(port), Some(token)) = (cfg.port, cfg.token_file.clone()) else {
        return Err("ha_registry needs port and token_file".into());
    };
    let host = DaemonHost {
        shutdown: rt.shutdown.clone(),
    };
    let syncer = Syncer::new(
        Arc::clone(&rt.tron),
        &format!("ha-registry-{}", crate::up::now_ms()),
    );
    let h = std::thread::Builder::new()
        .name("ha-registry".into())
        .spawn(move || {
            let timing = Timing::default();
            while !host.stopping() {
                let wait = match registry::fetch(&cfg.host, port, &token, &host, &timing) {
                    Ok(reg) => match syncer.sync(&reg, cfg.places) {
                        Ok(r) => {
                            logging::info(
                                "home assistant registry read",
                                &[
                                    ("suggested", &r.suggested.to_string()),
                                    ("places_created", &r.places_created.to_string()),
                                    ("places_adopted", &r.places_adopted.to_string()),
                                ],
                            );
                            Duration::from_secs(u64::from(cfg.every_min) * 60)
                        }
                        Err(e) => {
                            logging::warn("home assistant registry not saved", &[("error", &e)]);
                            Duration::from_secs(300)
                        }
                    },
                    Err(e) => {
                        logging::warn("home assistant registry not read", &[("error", &e)]);
                        Duration::from_secs(300)
                    }
                };
                if host.sleep(wait) {
                    break;
                }
            }
        })
        .map_err(|e| format!("cannot start the registry reader: {e}"))?;
    Ok(vec![h])
}
