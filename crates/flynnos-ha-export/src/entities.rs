//! The entities, their Home Assistant discovery payloads and the state JSON
//! they read. One table drives both, so a template can never name a key the
//! state does not carry (a test checks every one).

use crate::config::HaExport;
use crate::model::*;
use crate::time::{iso_date, iso_utc};
use serde_json::{Map, Value, json};

/// The one HA device every entity belongs to.
pub const DEVICE_ID: &str = "arcade_flynnos";
pub const DEVICE_NAME: &str = "ARCADE FlynnOS";

/// The five summary sensors (FT-303) on the one device, by entity id. Ids
/// are fixed for good (a changed id orphans the entity in Home Assistant);
/// only names may change. "Needs you" is the older `sea_waiting_on_flynn`.
pub const SUMMARY: [&str; 5] = [
    "sea_waiting_on_flynn",
    "due_today",
    "overdue",
    "next_due",
    "backup_age",
];

/// How often each group is published (seconds).
pub const STATUS_EVERY_S: u64 = 60;
pub const SERVICES_EVERY_S: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Sensor,
    BinarySensor,
}

impl Component {
    pub fn as_str(self) -> &'static str {
        match self {
            Component::Sensor => "sensor",
            Component::BinarySensor => "binary_sensor",
        }
    }
}

/// Which state topic an entity reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// `<prefix>/state`, every 60 s.
    Status,
    /// `<prefix>/services`, every 30 s.
    Services,
}

impl Group {
    pub fn every_s(self) -> u64 {
        match self {
            Group::Status => STATUS_EVERY_S,
            Group::Services => SERVICES_EVERY_S,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntitySpec {
    /// The id fragment: unique within the device, `[a-z0-9_]`.
    pub object: String,
    pub name: String,
    pub component: Component,
    pub group: Group,
    /// The key in the state JSON this entity reads.
    pub key: String,
    pub device_class: Option<&'static str>,
    pub unit: Option<&'static str>,
    pub state_class: Option<&'static str>,
    pub icon: Option<&'static str>,
    pub diagnostic: bool,
    /// For `enum` sensors: the values it can take.
    pub options: Option<&'static [&'static str]>,
}

impl EntitySpec {
    fn new(component: Component, group: Group, object: &str, name: &str) -> EntitySpec {
        EntitySpec {
            object: object.into(),
            name: name.into(),
            component,
            group,
            key: object.into(),
            device_class: None,
            unit: None,
            state_class: None,
            icon: None,
            diagnostic: false,
            options: None,
        }
    }
    fn class(mut self, c: &'static str) -> Self {
        self.device_class = Some(c);
        self
    }
    fn icon(mut self, i: &'static str) -> Self {
        self.icon = Some(i);
        self
    }
    fn unit(mut self, u: &'static str) -> Self {
        self.unit = Some(u);
        self
    }
    fn measurement(mut self) -> Self {
        self.state_class = Some("measurement");
        self
    }
    fn diagnostic(mut self) -> Self {
        self.diagnostic = true;
        self
    }
}

use Component::{BinarySensor as B, Sensor as S};
use Group::{Services as Svc, Status as St};

/// Title-case a unit for a name: `flynnos-preview` is `flynnos-preview`,
/// kept as the unit is spelled (people grep for it).
fn unit_name(u: &str) -> String {
    u.to_string()
}

/// Every fixed entity. The Up list's entities are added by [`up_entities`].
pub fn static_entities() -> Vec<EntitySpec> {
    let mut v = vec![
        EntitySpec::new(S, St, "version", "FlynnOS version")
            .icon("mdi:tag-outline")
            .diagnostic(),
        EntitySpec::new(S, St, "uptime", "flynnosd uptime")
            .class("duration")
            .unit("s")
            .measurement()
            .diagnostic(),
    ];
    for unit in SERVICES {
        let id = slug(unit);
        let mut state = EntitySpec::new(
            S,
            Svc,
            &format!("svc_{id}_state"),
            &format!("{} state", unit_name(unit)),
        )
        .icon("mdi:cog-outline");
        state.key = format!("svc_{id}_state");
        let mut problem = EntitySpec::new(
            B,
            Svc,
            &format!("svc_{id}_problem"),
            &format!("{} problem", unit_name(unit)),
        )
        .class("problem");
        problem.key = format!("svc_{id}_problem");
        v.push(state);
        v.push(problem);
    }
    v.extend([
        EntitySpec::new(S, St, "sea_open", "Open tickets")
            .icon("mdi:ticket-outline")
            .unit("tickets")
            .measurement(),
        EntitySpec::new(S, St, "sea_waiting_on_flynn", "Needs you")
            .icon("mdi:account-clock-outline")
            .unit("tickets")
            .measurement(),
        EntitySpec::new(S, St, "due_today", "Due today")
            .icon("mdi:calendar-today")
            .unit("tickets")
            .measurement(),
        EntitySpec::new(S, St, "overdue", "Overdue")
            .icon("mdi:calendar-alert")
            .unit("tickets")
            .measurement(),
        EntitySpec::new(S, St, "next_due", "Next due").class("date"),
        EntitySpec::new(S, St, "backup_age", "Backup age")
            .class("duration")
            .unit("h")
            .measurement(),
        EntitySpec::new(S, St, "sea_active", "Active tickets")
            .icon("mdi:progress-wrench")
            .unit("tickets")
            .measurement(),
        EntitySpec::new(S, St, "sea_unanswered_questions", "Unanswered questions")
            .icon("mdi:help-circle-outline")
            .unit("questions")
            .measurement(),
    ]);
    for (id, unit) in BACKUPS {
        let pretty = unit.replace('-', " ");
        v.push(
            EntitySpec::new(
                S,
                St,
                &format!("{id}_last"),
                &format!("{pretty} last success"),
            )
            .class("timestamp")
            .diagnostic(),
        );
        v.push(
            EntitySpec::new(S, St, &format!("{id}_result"), &format!("{pretty} result"))
                .icon("mdi:backup-restore")
                .diagnostic(),
        );
        v.push(
            EntitySpec::new(B, St, &format!("{id}_stale"), &format!("{pretty} stale"))
                .class("problem"),
        );
    }
    v.extend([
        EntitySpec::new(S, St, "health_problems", "Health problems")
            .icon("mdi:heart-broken-outline")
            .unit("targets")
            .measurement(),
        EntitySpec::new(B, St, "health_problem", "Something is down").class("problem"),
        EntitySpec::new(S, St, "apt_upgrades", "Apt upgrades available")
            .icon("mdi:package-up")
            .unit("packages")
            .measurement(),
        EntitySpec::new(B, St, "reboot_required", "Reboot required").class("problem"),
        EntitySpec::new(S, St, "last_update", "FlynnOS last updated")
            .class("timestamp")
            .diagnostic(),
    ]);
    v
}

/// The Up list (F-046): per target a state (the health model's words, see
/// [`UP_STATES`]) and a last seen. Ids are made safe first ([`clean_up`]):
/// only the slug ever reaches a topic, a `unique_id` or a template.
pub fn up_entities(entries: &[UpEntry]) -> Vec<EntitySpec> {
    let mut v = Vec::new();
    for e in clean_up(entries).0 {
        let mut state =
            EntitySpec::new(S, St, &format!("up_{}", e.id), &format!("{} (up)", e.name))
                .class("enum")
                .icon("mdi:lan-connect");
        state.options = Some(UP_STATES);
        let mut seen = EntitySpec::new(
            S,
            St,
            &format!("up_{}_seen", e.id),
            &format!("{} last seen", e.name),
        )
        .class("timestamp")
        .diagnostic();
        seen.key = format!("up_{}_seen", e.id);
        v.push(state);
        v.push(seen);
    }
    v
}

fn availability_topic(cfg: &HaExport) -> String {
    format!("{}/availability", cfg.topic_prefix)
}

pub fn state_topic(cfg: &HaExport, g: Group) -> String {
    match g {
        Group::Status => format!("{}/state", cfg.topic_prefix),
        Group::Services => format!("{}/services", cfg.topic_prefix),
    }
}

pub fn availability(cfg: &HaExport) -> String {
    availability_topic(cfg)
}

pub fn discovery_topic(cfg: &HaExport, e: &EntitySpec) -> String {
    format!(
        "{}/{}/{DEVICE_ID}/{}/config",
        cfg.discovery_prefix,
        e.component.as_str(),
        e.object
    )
}

/// The retained discovery config for one entity.
pub fn discovery_payload(cfg: &HaExport, e: &EntitySpec, version: &str) -> Value {
    let mut p = Map::new();
    p.insert("name".into(), json!(e.name));
    p.insert(
        "unique_id".into(),
        json!(format!("{DEVICE_ID}_{}", e.object)),
    );
    p.insert("has_entity_name".into(), json!(true));
    p.insert("state_topic".into(), json!(state_topic(cfg, e.group)));
    p.insert(
        "value_template".into(),
        json!(format!("{{{{ value_json.{} }}}}", e.key)),
    );
    p.insert("availability_topic".into(), json!(availability_topic(cfg)));
    p.insert("payload_available".into(), json!("online"));
    p.insert("payload_not_available".into(), json!("offline"));
    // If the publisher stalls (no message for five periods) HA marks the
    // entity unavailable by itself; the last will only covers a dead link.
    p.insert("expire_after".into(), json!(e.group.every_s() * 5));
    if let Some(c) = e.device_class {
        p.insert("device_class".into(), json!(c));
    }
    if let Some(u) = e.unit {
        p.insert("unit_of_measurement".into(), json!(u));
    }
    if let Some(s) = e.state_class {
        p.insert("state_class".into(), json!(s));
    }
    if let Some(i) = e.icon {
        p.insert("icon".into(), json!(i));
    }
    if let Some(o) = e.options {
        p.insert("options".into(), json!(o));
    }
    if e.diagnostic {
        p.insert("entity_category".into(), json!("diagnostic"));
    }
    let mut device = json!({
        "identifiers": [DEVICE_ID],
        "name": DEVICE_NAME,
        "manufacturer": "FlynnOS",
        "model": "flynnosd on Raspberry Pi CM4",
        "sw_version": version,
    });
    // The device page's link to the Portal, only when one is configured.
    if let Some(url) = &cfg.portal_url {
        device["configuration_url"] = json!(url);
    }
    p.insert("device".into(), device);
    p.insert(
        "origin".into(),
        json!({"name": "flynnos-ha-export", "sw_version": version}),
    );
    Value::Object(p)
}

fn onoff(b: Option<bool>) -> Value {
    match b {
        Some(true) => json!("ON"),
        Some(false) => json!("OFF"),
        None => Value::Null,
    }
}

fn opt<T: Into<Value>>(v: Option<T>) -> Value {
    v.map(Into::into).unwrap_or(Value::Null)
}

/// The JSON for `<prefix>/services`. An unknown state is `null` (HA shows
/// "unknown"), never a guess.
pub fn services_json(s: &ServicesSnapshot) -> Value {
    let mut m = Map::new();
    for (unit, st) in &s.units {
        let id = slug(unit);
        m.insert(
            format!("svc_{id}_state"),
            opt(st.as_ref().map(|x| x.text.clone())),
        );
        m.insert(
            format!("svc_{id}_problem"),
            onoff(st.as_ref().map(|x| x.problem)),
        );
    }
    Value::Object(m)
}

/// Hours since the newest Sea backup, to one decimal; `None` (unknown) when
/// there has never been one. A clock set back is 0, not a negative age.
fn backup_age_h(b: &BackupReport, now: i64) -> Option<f64> {
    let secs = now.saturating_sub(b.last_success?).max(0);
    Some((secs as f64 / 360.0).round() / 10.0)
}

/// The JSON for `<prefix>/state`.
pub fn status_json(s: &StatusSnapshot, now: i64) -> Value {
    let mut m = Map::new();
    m.insert("version".into(), json!(s.version));
    m.insert("build".into(), opt(s.build.clone()));
    m.insert("uptime".into(), json!(s.uptime_s));
    let sea = s.sea;
    m.insert("sea_open".into(), opt(sea.map(|c| c.open)));
    m.insert(
        "sea_waiting_on_flynn".into(),
        opt(sea.map(|c| c.waiting_on_flynn)),
    );
    m.insert("sea_active".into(), opt(sea.map(|c| c.active)));
    m.insert(
        "sea_unanswered_questions".into(),
        opt(sea.map(|c| c.unanswered_questions)),
    );
    m.insert("due_today".into(), opt(sea.map(|c| c.due_today)));
    m.insert("overdue".into(), opt(sea.map(|c| c.overdue)));
    m.insert(
        "next_due".into(),
        opt(sea.and_then(|c| c.next_due).map(iso_date)),
    );
    m.insert("backup_age".into(), opt(backup_age_h(&s.sea_backup, now)));
    for ((id, _), r) in BACKUPS.iter().zip([&s.sea_backup, &s.vaultwarden_backup]) {
        m.insert(format!("{id}_last"), opt(r.last_success.map(iso_utc)));
        m.insert(format!("{id}_result"), json!(r.result.text()));
        m.insert(format!("{id}_stale"), onoff(r.stale(now)));
    }
    // FlynnOS health into HA for alarms (FT-306): how many Up targets are
    // down, key-failed or stale; unknown (never 0) when none is listed
    let problems = up_problems(&s.up);
    m.insert("health_problems".into(), opt(problems));
    m.insert("health_problem".into(), onoff(problems.map(|n| n > 0)));
    m.insert("apt_upgrades".into(), opt(s.apt_upgrades));
    m.insert("reboot_required".into(), onoff(s.reboot_required));
    m.insert("last_update".into(), opt(s.last_update.map(iso_utc)));
    for e in &clean_up(&s.up).0 {
        m.insert(format!("up_{}", e.id), json!(e.state.as_str()));
        m.insert(format!("up_{}_seen", e.id), opt(e.last_seen.map(iso_utc)));
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    pub(crate) fn cfg() -> HaExport {
        HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            ..HaExport::default()
        }
    }

    pub(crate) fn snapshot() -> StatusSnapshot {
        let ok = BackupReport {
            result: BackupResult::Ok,
            last_success: Some(1_700_000_000),
        };
        StatusSnapshot {
            version: "0.1.0",
            build: Some("abc1234".into()),
            uptime_s: 3600,
            sea: Some(SeaCounts {
                open: 12,
                waiting_on_flynn: 3,
                active: 2,
                unanswered_questions: 1,
                due_today: 2,
                overdue: 4,
                next_due: Some(19_782),
            }),
            sea_backup: ok,
            vaultwarden_backup: BackupReport {
                result: BackupResult::Failed,
                last_success: None,
            },
            apt_upgrades: Some(4),
            reboot_required: Some(false),
            last_update: Some(1_699_000_000),
            up: vec![UpEntry {
                id: "eg4_inverter".into(),
                name: "EG4 inverter".into(),
                state: State::Stale,
                last_seen: Some(1_699_999_000),
            }],
        }
    }

    pub(crate) fn services() -> ServicesSnapshot {
        ServicesSnapshot {
            units: SERVICES
                .iter()
                .map(|u| {
                    (
                        *u,
                        Some(ServiceState {
                            text: "active (running)".into(),
                            problem: false,
                        }),
                    )
                })
                .collect(),
        }
    }

    fn all(up: &[UpEntry]) -> Vec<EntitySpec> {
        let mut v = static_entities();
        v.extend(up_entities(up));
        v
    }

    #[test]
    fn ids_are_unique_and_clean() {
        let snap = snapshot();
        let mut seen = BTreeSet::new();
        for e in all(&snap.up) {
            assert!(seen.insert(e.object.clone()), "duplicate {}", e.object);
            assert!(
                e.object
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{}",
                e.object
            );
        }
        // 1 version + 1 uptime + 5x2 services + 4 sea + 4 summary + 2x3 backups
        // + 2 health + 3 system
        assert_eq!(static_entities().len(), 31);
    }

    #[test]
    fn discovery_payload_shape() {
        let c = cfg();
        let e = static_entities()
            .into_iter()
            .find(|e| e.object == "sea_waiting_on_flynn")
            .unwrap();
        let p = discovery_payload(&c, &e, "0.1.0");
        assert_eq!(
            discovery_topic(&c, &e),
            "homeassistant/sensor/arcade_flynnos/sea_waiting_on_flynn/config"
        );
        assert_eq!(p["name"], "Needs you");
        assert_eq!(p["unique_id"], "arcade_flynnos_sea_waiting_on_flynn");
        assert_eq!(p["has_entity_name"], true);
        assert_eq!(p["state_topic"], "flynnos/arcade/state");
        assert_eq!(p["value_template"], "{{ value_json.sea_waiting_on_flynn }}");
        assert_eq!(p["availability_topic"], "flynnos/arcade/availability");
        assert_eq!(p["payload_available"], "online");
        assert_eq!(p["payload_not_available"], "offline");
        assert_eq!(p["state_class"], "measurement");
        assert_eq!(p["expire_after"], 300);
        // one device, shared by every entity
        assert_eq!(p["device"]["identifiers"], json!(["arcade_flynnos"]));
        assert_eq!(p["device"]["name"], "ARCADE FlynnOS");
        assert_eq!(p["device"]["sw_version"], "0.1.0");
        // read-only: no command or set topic anywhere in any payload
        for e in all(&snapshot().up) {
            let p = discovery_payload(&c, &e, "0.1.0");
            for k in p.as_object().unwrap().keys() {
                assert!(
                    !k.contains("command") && !k.contains("set_topic"),
                    "{} has {k}",
                    e.object
                );
            }
        }
    }

    #[test]
    fn binary_sensors_are_problem_class_and_services_are_faster() {
        let c = cfg();
        let e = static_entities()
            .into_iter()
            .find(|e| e.object == "svc_caddy_problem")
            .unwrap();
        let p = discovery_payload(&c, &e, "0.1.0");
        assert_eq!(
            discovery_topic(&c, &e),
            "homeassistant/binary_sensor/arcade_flynnos/svc_caddy_problem/config"
        );
        assert_eq!(p["device_class"], "problem");
        assert_eq!(p["state_topic"], "flynnos/arcade/services");
        assert_eq!(p["expire_after"], 150);
        let stale = static_entities()
            .into_iter()
            .find(|e| e.object == "sea_backup_stale")
            .unwrap();
        assert_eq!(
            discovery_payload(&c, &stale, "x")["device_class"],
            "problem"
        );
    }

    #[test]
    fn custom_prefixes_apply() {
        let c = HaExport {
            topic_prefix: "x/y".into(),
            discovery_prefix: "ha".into(),
            ..cfg()
        };
        let e = &static_entities()[0];
        assert_eq!(
            discovery_topic(&c, e),
            "ha/sensor/arcade_flynnos/version/config"
        );
        assert_eq!(discovery_payload(&c, e, "1")["state_topic"], "x/y/state");
        assert_eq!(availability(&c), "x/y/availability");
    }

    #[test]
    fn every_template_key_is_in_its_state_json() {
        let snap = snapshot();
        let (st, sv) = (
            status_json(&snap, 1_700_001_000),
            services_json(&services()),
        );
        for e in all(&snap.up) {
            let json = match e.group {
                Group::Status => &st,
                Group::Services => &sv,
            };
            assert!(
                json.get(&e.key).is_some(),
                "{} reads missing key {}",
                e.object,
                e.key
            );
        }
    }

    #[test]
    fn state_mapping() {
        let now = 1_700_001_000;
        let j = status_json(&snapshot(), now);
        assert_eq!(j["sea_open"], 12);
        assert_eq!(j["sea_waiting_on_flynn"], 3);
        assert_eq!(j["sea_active"], 2);
        assert_eq!(j["sea_unanswered_questions"], 1);
        assert_eq!(j["sea_backup_last"], "2023-11-14T22:13:20+00:00");
        assert_eq!(j["sea_backup_result"], "ok");
        assert_eq!(j["sea_backup_stale"], "OFF");
        assert_eq!(j["vaultwarden_backup_result"], "failed");
        assert_eq!(j["vaultwarden_backup_last"], Value::Null);
        assert_eq!(
            j["vaultwarden_backup_stale"], "ON",
            "never succeeded is a problem"
        );
        assert_eq!(j["apt_upgrades"], 4);
        assert_eq!(j["reboot_required"], "OFF");
        assert_eq!(j["last_update"], "2023-11-03T08:26:40+00:00");
        assert_eq!(j["up_eg4_inverter"], "stale");
        assert_eq!(j["up_eg4_inverter_seen"], "2023-11-14T21:56:40+00:00");
        // a stale backup turns the problem on
        let mut old = snapshot();
        old.sea_backup.last_success = Some(now - 27 * 3600);
        assert_eq!(status_json(&old, now)["sea_backup_stale"], "ON");
        // unknowns are null, never zero
        let mut none = snapshot();
        none.sea = None;
        none.apt_upgrades = None;
        none.reboot_required = None;
        none.last_update = None;
        let j = status_json(&none, now);
        for k in [
            "sea_open",
            "sea_active",
            "apt_upgrades",
            "reboot_required",
            "last_update",
        ] {
            assert_eq!(j[k], Value::Null, "{k}");
        }
    }

    #[test]
    fn summary_sensors_are_on_the_one_device_with_fixed_ids() {
        let c = cfg();
        let all = static_entities();
        // the ids and unique ids are frozen: HA would orphan a renamed one
        let want = [
            ("sea_waiting_on_flynn", "Needs you"),
            ("due_today", "Due today"),
            ("overdue", "Overdue"),
            ("next_due", "Next due"),
            ("backup_age", "Backup age"),
        ];
        assert_eq!(
            SUMMARY.map(String::from),
            want.map(|(id, _)| id.to_string())
        );
        for (id, name) in want {
            let e = all.iter().find(|e| e.object == id).unwrap();
            assert_eq!(e.component, Component::Sensor);
            assert_eq!(e.group, Group::Status);
            assert!(!e.diagnostic, "{id} is a headline sensor");
            let p = discovery_payload(&c, e, "0.1.0");
            assert_eq!(p["name"], name);
            assert_eq!(p["unique_id"], format!("arcade_flynnos_{id}"));
            assert_eq!(
                discovery_topic(&c, e),
                format!("homeassistant/sensor/arcade_flynnos/{id}/config")
            );
            assert_eq!(p["device"]["identifiers"], json!(["arcade_flynnos"]));
            assert_eq!(p["device"]["name"], "ARCADE FlynnOS");
        }
        // no second device anywhere in the table
        for e in all {
            let p = discovery_payload(&c, &e, "0.1.0");
            assert_eq!(p["device"]["identifiers"], json!(["arcade_flynnos"]));
        }
        let find = |id: &str| {
            discovery_payload(
                &c,
                static_entities().iter().find(|e| e.object == id).unwrap(),
                "x",
            )
        };
        assert_eq!(find("next_due")["device_class"], "date");
        assert!(find("next_due").get("unit_of_measurement").is_none());
        assert_eq!(find("backup_age")["device_class"], "duration");
        assert_eq!(find("backup_age")["unit_of_measurement"], "h");
        assert_eq!(find("due_today")["unit_of_measurement"], "tickets");
        assert_eq!(find("overdue")["unit_of_measurement"], "tickets");
    }

    #[test]
    fn device_page_links_to_the_portal_only_when_configured() {
        let e = &static_entities()[0];
        let none = discovery_payload(&cfg(), e, "x");
        assert!(none["device"].get("configuration_url").is_none());
        let with = HaExport {
            portal_url: Some("https://portal.example.test/".into()),
            ..cfg()
        };
        for e in static_entities() {
            let p = discovery_payload(&with, &e, "x");
            assert_eq!(
                p["device"]["configuration_url"],
                "https://portal.example.test/"
            );
            // identity is unchanged by the link
            assert_eq!(p["device"]["identifiers"], json!(["arcade_flynnos"]));
        }
    }

    #[test]
    fn summary_state_with_data() {
        let now = 1_700_001_000; // the backup is 1000 s old
        let j = status_json(&snapshot(), now);
        assert_eq!(j["sea_waiting_on_flynn"], 3);
        assert_eq!(j["due_today"], 2);
        assert_eq!(j["overdue"], 4);
        assert_eq!(j["next_due"], "2024-02-29");
        assert_eq!(j["backup_age"], 0.3);
        // a day and a half
        let j = status_json(&snapshot(), 1_700_000_000 + 36 * 3600);
        assert_eq!(j["backup_age"], 36.0);
        // zero is a real count, not an unknown
        let mut zero = snapshot();
        zero.sea = Some(SeaCounts::default());
        let j = status_json(&zero, now);
        assert_eq!(j["due_today"], 0);
        assert_eq!(j["overdue"], 0);
        assert_eq!(
            j["next_due"],
            Value::Null,
            "no due date: unknown, not made up"
        );
        // a clock set back is not a negative age
        assert_eq!(status_json(&snapshot(), 1_600_000_000)["backup_age"], 0.0);
    }

    #[test]
    fn summary_state_without_data_is_unknown_not_zero() {
        let mut none = snapshot();
        none.sea = None;
        none.sea_backup.last_success = None;
        let j = status_json(&none, 1_700_001_000);
        for k in SUMMARY {
            assert_eq!(j[k], Value::Null, "{k}");
        }
        // the Sea numbers can be missing while the backup is known, and the
        // other way round
        let mut only_sea = snapshot();
        only_sea.sea_backup.last_success = None;
        let j = status_json(&only_sea, 1_700_001_000);
        assert_eq!(j["backup_age"], Value::Null);
        assert_eq!(j["overdue"], 4);
    }

    #[test]
    fn only_counts_and_one_date_cross() {
        let j = status_json(&snapshot(), 1_700_001_000);
        for k in ["due_today", "overdue", "next_due", "backup_age"] {
            let v = &j[k];
            assert!(
                v.is_number() || (k == "next_due" && v.as_str().is_some_and(|d| d.len() == 10)),
                "{k}: {v}"
            );
        }
    }

    #[test]
    fn services_state_mapping() {
        let mut s = services();
        s.units[2].1 = Some(ServiceState {
            text: "failed (failed)".into(),
            problem: true,
        });
        s.units[3].1 = None;
        let j = services_json(&s);
        assert_eq!(j["svc_flynnosd_problem"], "OFF");
        assert_eq!(j["svc_flynnosd_state"], "active (running)");
        assert_eq!(j["svc_vaultwarden_problem"], "ON");
        assert_eq!(j["svc_vaultwarden_state"], "failed (failed)");
        assert_eq!(j["svc_caddy_problem"], Value::Null);
        assert_eq!(j["svc_caddy_state"], Value::Null);
        assert!(
            j.get("svc_flynnos_preview_problem").is_some(),
            "dashes become _"
        );
    }

    #[test]
    fn up_entities_are_one_enum_and_one_timestamp_each() {
        let snap = snapshot();
        let v = up_entities(&snap.up);
        assert_eq!(v.len(), 2);
        let p = discovery_payload(&cfg(), &v[0], "x");
        assert_eq!(p["device_class"], "enum");
        assert_eq!(
            p["options"],
            json!([
                "down",
                "key_failed",
                "stale",
                "updating",
                "unknown",
                "up",
                "off"
            ])
        );
        assert_eq!(
            discovery_payload(&cfg(), &v[1], "x")["device_class"],
            "timestamp"
        );
        assert!(up_entities(&[]).is_empty());
    }

    #[test]
    fn hostile_ids_never_reach_a_topic_unique_id_or_template() {
        let hostile = ["a}}{{x", "a/b", "+", "a\"b", "#", "x\n/../y"];
        let entries: Vec<UpEntry> = hostile
            .iter()
            .map(|id| UpEntry {
                id: (*id).into(),
                name: "Name".into(),
                state: State::Up,
                last_seen: Some(1),
            })
            .collect();
        let c = cfg();
        let specs = up_entities(&entries);
        // "+" and "#" have no letters or digits and `a"b` repeats a_b: three
        // targets stay, two entities each
        assert_eq!(specs.len(), 3 * 2);
        for e in &specs {
            let p = discovery_payload(&c, e, "x");
            let topic = discovery_topic(&c, e);
            // the entity part is one clean path segment
            let object = topic.rsplit('/').nth(1).unwrap();
            assert!(
                object
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{topic}"
            );
            assert_eq!(topic.matches('/').count(), 4, "{topic}");
            let uid = p["unique_id"].as_str().unwrap();
            assert!(
                uid.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            );
            let t = p["value_template"].as_str().unwrap();
            let key = t
                .strip_prefix("{{ value_json.")
                .and_then(|r| r.strip_suffix(" }}"))
                .unwrap();
            assert!(
                key.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{t}"
            );
        }
        let snap = StatusSnapshot {
            up: entries,
            ..snapshot()
        };
        let j = status_json(&snap, 0);
        for k in j.as_object().unwrap().keys() {
            assert!(
                k.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{k}"
            );
        }
        assert_eq!(j["up_a_x"], "up");
        assert_eq!(j["up_a_b"], "up");
        // `a"b` slugs to a_b as well: the first one wins, not both
        assert_eq!(specs.iter().filter(|e| e.object == "up_a_b").count(), 1);
    }

    #[test]
    fn an_off_target_publishes_off() {
        let mut snap = snapshot();
        snap.up[0].state = State::Off;
        snap.up[0].last_seen = None;
        let j = status_json(&snap, 0);
        assert_eq!(j["up_eg4_inverter"], "off");
        assert_eq!(j["up_eg4_inverter_seen"], Value::Null);
        assert!(UP_STATES.contains(&"off"));
    }

    #[test]
    fn health_goes_to_ha_for_alarms_and_unknown_is_never_zero() {
        // the snapshot has one stale target
        let j = status_json(&snapshot(), 0);
        assert_eq!(j["health_problems"], 1);
        assert_eq!(j["health_problem"], "ON");
        let mut fine = snapshot();
        fine.up[0].state = State::Up;
        let j = status_json(&fine, 0);
        assert_eq!(j["health_problems"], 0);
        assert_eq!(j["health_problem"], "OFF");
        let mut off = snapshot();
        off.up[0].state = State::Off;
        assert_eq!(status_json(&off, 0)["health_problem"], "OFF");
        let mut none = snapshot();
        none.up.clear();
        let j = status_json(&none, 0);
        assert_eq!(j["health_problems"], Value::Null);
        assert_eq!(j["health_problem"], Value::Null);
        let c = cfg();
        let e = static_entities()
            .into_iter()
            .find(|e| e.object == "health_problem")
            .unwrap();
        assert_eq!(discovery_payload(&c, &e, "x")["device_class"], "problem");
    }
}
