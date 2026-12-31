//! `[ha_export]`: the Home Assistant status publisher, wired into the
//! service. The publisher itself is the `flynnos-ha-export` crate; this file
//! only feeds it what flynnosd knows (the ledger's ticket counts, RECOGNIZER's
//! apt and backup readings, its own uptime) and gives it the shutdown and
//! the log. Read-only: nothing here writes to the ledger.

use crate::daemon::Runtime;
use crate::health::Status;
use crate::logging;
use flynnos_assets::computed::{
    OffsetFn, asset_readings, location, meter_defs, reading_at, ref_id, text,
};
use flynnos_assets::kinds::{ASSET, PLACE_PREFIX};
use flynnos_devices::health::{Board, State, TargetStatus, WatchedDevice};
use flynnos_ha_export::assets::{AssetFacts, MeterFact, MeterValue};
use flynnos_ha_export::collect::Inputs;
use flynnos_ha_export::model::{SeaCounts, UpEntry};
use flynnos_ha_export::mqtt::{Host, Level};
use flynnos_ha_export::update::Installer;
use flynnos_items::model::View;
use flynnos_items::schema::Schema;
use flynnos_mcp::waiting::on_flynn;
use flynnos_platform::Shutdown;
use flynnos_tickets::computed::{
    DAY_MS, DayFn, Weights, When, computed, day_number, group_of, parse_when,
};
use flynnos_tickets::kinds::{Group, is_ticket};
use recognizer::source::{RunError, Runner};
use serde_json::Value;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Count the Sea for Home Assistant: numbers only, never a ticket's text.
///
/// - open: tickets not closed and not in a finished group;
/// - waiting on Flynn: the list `brief`, Home and Now show
///   ([`flynnos_mcp::waiting::on_flynn`]);
/// - active: open tickets in the active group (doing, exploring, discussing);
/// - unanswered questions: open questions with no `answer` (TK-015's meaning);
/// - overdue: open tickets the tickets plugin itself computes as `overdue`
///   (a bare date is overdue from the next day, home zone, F-013);
/// - due today: open, not overdue tickets whose `due` falls on today's home
///   date (an exact time later today counts);
/// - next due: the earliest `due` day among open, not overdue tickets, if any.
///
/// `now` is milliseconds since the epoch and `day` turns one into the home
/// zone's date, the same two inputs the plugin's own computed fields use.
/// Counts and one date: no title, id or text of any ticket is kept.
pub fn sea_counts(view: &View, schema: &dyn Schema, now: i64, day: &DayFn) -> SeaCounts {
    let mut c = SeaCounts {
        waiting_on_flynn: on_flynn(view, schema, now).len() as u32,
        ..SeaCounts::default()
    };
    let today = day_number(&day(now)).unwrap_or(now.div_euclid(DAY_MS));
    let weights = Weights::default();
    for it in view
        .items
        .values()
        .filter(|i| !i.voided && is_ticket(&i.kind) && i.closed.is_none())
    {
        let group = group_of(it);
        if group.is_some_and(Group::finished) {
            continue;
        }
        c.open += 1;
        if group == Some(Group::Active) {
            c.active += 1;
        }
        if it.kind == "question" && !it.fields.contains_key("answer") {
            c.unanswered_questions += 1;
        }
        if computed(view, it, now, day, &weights).get("overdue") == Some(&Value::Bool(true)) {
            c.overdue += 1;
            continue;
        }
        let due = it
            .fields
            .get("due")
            .and_then(Value::as_str)
            .and_then(parse_when)
            .map(|w| match w {
                When::Day(d) => d,
                When::At(t) => day_number(&day(t)).unwrap_or(t.div_euclid(DAY_MS)),
            });
        if let Some(d) = due {
            if d == today {
                c.due_today += 1;
            }
            c.next_due = Some(c.next_due.map_or(d, |n| n.min(d)));
        }
    }
    c
}

/// The assets Flynn switched **show in HA** on (FT-304), cut down to what may
/// leave: a name, make, model, lifecycle, the name of the place it is in, and
/// each declared meter's latest uncorrected reading. Only a **confirmed**
/// asset (an agent's suggestion is not shown until Flynn confirms it) and
/// only `show_in_ha = true`. Serial, plate, `external_ids`, price, notes,
/// place coordinates and location readings are never read here. The
/// publisher applies its own allowlist on top ([`flynnos_ha_export::assets`]).
pub fn asset_facts(view: &View, off: &OffsetFn) -> Vec<AssetFacts> {
    let mut out = Vec::new();
    for it in view.items.values().filter(|i| !i.voided && i.kind == ASSET) {
        if it.fields.get("show_in_ha").and_then(Value::as_bool) != Some(true)
            || text(it, "confirm") != Some("confirmed")
        {
            continue;
        }
        let rs = asset_readings(view, it.id, off);
        let mut meters = Vec::new();
        for (name, (unit, kind)) in meter_defs(it) {
            let Some(r) = rs.latest(&name) else {
                continue;
            };
            // The meter's declared kind decides what may leave: a number only
            // from a counter or gauge, text only from a text meter. A reading
            // of the other sort (a number on a text meter) is not sent.
            let value = match (kind.as_str(), r.fields.get("value")) {
                ("counter" | "gauge", Some(Value::Number(n))) => n.as_f64().map(MeterValue::Number),
                ("text", Some(Value::String(s))) => Some(MeterValue::Text(s.clone())),
                _ => None,
            };
            if let Some(value) = value {
                meters.push(MeterFact {
                    name,
                    unit: Some(unit),
                    value,
                    at: Some(reading_at(r, off).div_euclid(1000)),
                });
            }
        }
        let area = location(&rs, off)
            .as_ref()
            .and_then(|l| l.get("place"))
            .and_then(Value::as_str)
            .and_then(|p| ref_id(p, PLACE_PREFIX))
            .and_then(|id| view.items.get(&id))
            .filter(|p| !p.voided)
            .and_then(|p| text(p, "name"))
            .map(str::to_owned);
        out.push(AssetFacts {
            id: flynnos_items::ids::display(it.id),
            name: text(it, "name").unwrap_or_default().to_owned(),
            make: text(it, "make").map(str::to_owned),
            model: text(it, "model").map(str::to_owned),
            lifecycle: Some(text(it, "lifecycle").unwrap_or("in_service").to_owned()),
            area,
            meters,
        });
    }
    out
}

/// What the Install button starts: one systemd unit, `systemctl start
/// --no-block <unit>`. The unit runs the updater script, which installs only
/// the latest signed build, verifies it itself and rolls back a bad one.
pub(crate) struct SystemctlInstaller {
    unit: String,
    runner: Box<dyn Runner>,
}

impl SystemctlInstaller {
    fn new(unit: String) -> Self {
        SystemctlInstaller {
            unit,
            runner: Box::new(recognizer::source::StdRunner {
                timeout: Duration::from_secs(5),
            }),
        }
    }
}

impl Installer for SystemctlInstaller {
    fn start(&self) -> Result<(), String> {
        self.runner
            .run("/usr/bin/systemctl", &["start", "--no-block", &self.unit])
            .map(|_| ())
            .map_err(|e| match e {
                RunError::NotFound => "systemctl is not available".to_string(),
                _ => "systemctl could not start the update unit".to_string(),
            })
    }
}

/// Milliseconds since the epoch to whole seconds.
fn secs(ms: u64) -> i64 {
    (ms / 1000) as i64
}

struct DaemonInputs {
    /// The home zone's date for an instant (the plugin's own `DayFn`).
    day: DayFn,
    rt_tron: flynnos_items::ItemReader<disc_store_file::FileStore>,
    status: Arc<Status>,
    system: Arc<recognizer::SystemStatus>,
    up: Board,
    off: OffsetFn,
    /// Kora's urgent alerts go out as `something_down` (FT-793).
    kora: Option<Arc<kora::Kora>>,
}

impl Inputs for DaemonInputs {
    fn sea_counts(&self) -> Option<SeaCounts> {
        let schema = self.rt_tron.schema().clone();
        Some(
            self.rt_tron
                .read(|view, now| sea_counts(view, &*schema, now, &self.day)),
        )
    }

    fn apt_pending(&self) -> Option<u32> {
        let j = self.system.json(false);
        j["updates"]["pending"].as_u64().map(|n| n as u32)
    }

    fn sea_backup_file_epoch(&self) -> Option<i64> {
        let j = self.system.json(false);
        j["backup"]["modified_ms"].as_u64().map(secs)
    }

    fn uptime_s(&self) -> u64 {
        self.status.uptime_s()
    }

    fn up_list(&self) -> Vec<UpEntry> {
        up_entries(&self.up.snapshot(), &self.up.devices())
    }

    fn take_urgent(&self) -> u32 {
        self.kora.as_ref().map_or(0, |k| k.take_alerts())
    }

    fn assets(&self) -> Vec<AssetFacts> {
        self.rt_tron.read(|view, _| asset_facts(view, &self.off))
    }
}

/// The Up board as the publisher's list: one entry per target, in the
/// board's own words (`State::as_str`). A switched-off target stays on the
/// list as `off`. Ids are made safe later, in the publisher.
///
/// An always-on device (FT-1798) is on the list once: as the target at its
/// address, which keeps its entity name and reads `down` when the device is,
/// else as an entry of its own.
fn up_entries(board: &[TargetStatus], devices: &[WatchedDevice]) -> Vec<UpEntry> {
    let entry = |t: &TargetStatus| UpEntry {
        id: t.id.clone(),
        name: t.name.clone(),
        state: t.state,
        last_seen: t.last_seen_ms.map(|ms| ms.div_euclid(1000)),
    };
    let mut out: Vec<UpEntry> = board.iter().map(entry).collect();
    for d in devices {
        match out.iter().position(|e| d.targets.contains(&e.id)) {
            Some(i) if d.status.state == State::Down => out[i].state = State::Down,
            Some(_) => {}
            None => out.push(entry(&d.status)),
        }
    }
    out
}

pub(crate) struct DaemonHost {
    pub(crate) shutdown: Shutdown,
}

impl Host for DaemonHost {
    fn sleep(&self, d: Duration) -> bool {
        self.shutdown.sleep(d)
    }

    fn log(&self, level: Level, msg: &str) {
        match level {
            Level::Info => logging::info(msg, &[]),
            Level::Warn => logging::warn(msg, &[]),
            Level::Error => logging::error(msg, &[]),
        }
    }
}

/// Start the publisher if `[ha_export]` is enabled. An empty list when it is
/// off: nothing connects and no thread runs.
pub fn start(
    rt: &Runtime,
    system: Arc<recognizer::SystemStatus>,
) -> Result<Vec<JoinHandle<()>>, String> {
    let cfg = &rt.config.ha_export;
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let zone = rt.config.time_zone.clone();
    let inputs = DaemonInputs {
        off: flynnos_assets::computed::utc(),
        day: Arc::new(move |ms| zone.date(ms)),
        rt_tron: rt.tron.reader(),
        status: Arc::clone(&rt.status),
        system,
        up: rt.up.clone(),
        kora: rt.kora.clone(),
    };
    let version = env!("CARGO_PKG_VERSION");
    let collector = flynnos_ha_export::Collector::new(Box::new(inputs), version)
        .with_latest_file(cfg.latest_file.clone());
    let installer: Option<Arc<dyn Installer>> = cfg
        .install_unit
        .clone()
        .map(|u| Arc::new(SystemctlInstaller::new(u)) as Arc<dyn Installer>);
    let host = Arc::new(DaemonHost {
        shutdown: rt.shutdown.clone(),
    });
    let handles = flynnos_ha_export::mqtt::start(cfg.clone(), collector, version, host, installer)?;
    logging::info(
        "home assistant export on",
        &[("broker", &format!("{}:{}", cfg.host, cfg.port))],
    );
    Ok(handles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_devices::health::State;
    use flynnos_items::ManualClock;
    use flynnos_items::store::CounterRng;
    use flynnos_tron::{Done, Principal, Tron, TronConfig};
    use serde_json::{Value, json};
    use std::sync::Mutex;

    fn boot() -> Tron<MemStore> {
        let mut b = flynnos_tron::Plugins::builder();
        b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
            .unwrap();
        Tron::boot(
            MemStore::new(),
            b.build(),
            TronConfig {
                owner_verifier: None,
                exporter: None,
                devices: None,
            },
            Arc::new(ManualClock::new(1_800_000_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    fn run(t: &Tron<MemStore>, n: u32, ops: Value) {
        let who = Principal::mcp("claude", "s1");
        let p = t
            .plan(&who, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        match t.apply(&who, p.n, &format!("k-test-{n:06}")) {
            Ok(Done::Applied(_)) => {}
            other => panic!("{other:?}"),
        }
    }

    /// The ledger's counts at the test clock, days in UTC.
    fn counts(t: &Tron<MemStore>) -> SeaCounts {
        let day = flynnos_tickets::computed::utc_day();
        let schema = t.reader().schema().clone();
        t.reader().read(|v, now| sea_counts(v, &*schema, now, &day))
    }

    /// Today (the test clock's UTC date) as a day number, and a date `n`
    /// days from it as text.
    fn today() -> i64 {
        1_800_000_000_000i64.div_euclid(DAY_MS)
    }

    fn date(offset: i64) -> String {
        let (y, m, d) = flynnos_tickets::computed::civil_from_days(today() + offset);
        format!("{y:04}-{m:02}-{d:02}")
    }

    fn task_due(subject: &str, due: Option<String>) -> Value {
        let mut f = json!({"subject": subject});
        if let Some(d) = due {
            f["due"] = json!(d);
        }
        json!({"op":"create","kind":"task","fields":f})
    }

    #[test]
    fn due_and_overdue_counts_and_the_next_due_day() {
        let t = boot();
        run(
            &t,
            1,
            json!([
                task_due("Pump A late", Some(date(-1))),       // FT-1 overdue
                task_due("Pump B today", Some(date(0))),       // FT-2 due today
                task_due("Pump C tomorrow", Some(date(1))),    // FT-3 later
                task_due("Pump D undated", None),              // FT-4
                task_due("Pump E closed", Some(date(-2))),     // FT-5 closed
                task_due("Pump F voided", Some(date(0))),      // FT-6 voided
                task_due("Pump G much later", Some(date(30))), // FT-7
                task_due("Pump H also today", Some(date(0))),  // FT-8
            ]),
        );
        run(
            &t,
            2,
            json!([
                {"op":"close","id":"FT-5","expected_version":"v:1"},
                {"op":"void","id":"FT-6","expected_version":"v:1"},
            ]),
        );
        let c = counts(&t);
        assert_eq!(c.open, 6, "closed and voided are not open");
        assert_eq!(c.overdue, 1, "only the one due yesterday and still open");
        assert_eq!(c.due_today, 2, "two open tickets due today");
        assert_eq!(
            c.next_due,
            Some(today()),
            "today, not the overdue yesterday or the closed day before"
        );
    }

    #[test]
    fn next_due_skips_overdue_and_closed_and_is_none_without_a_date() {
        let t = boot();
        assert_eq!(counts(&t).next_due, None, "an empty ledger has no next due");
        run(
            &t,
            1,
            json!([
                task_due("Pump A late", Some(date(-3))),
                task_due("Pump B undated", None),
                task_due("Pump C closed", Some(date(2))),
            ]),
        );
        run(
            &t,
            2,
            json!([{"op":"close","id":"FT-3","expected_version":"v:1"}]),
        );
        let c = counts(&t);
        assert_eq!(c.overdue, 1);
        assert_eq!(c.due_today, 0);
        assert_eq!(c.next_due, None, "nothing open is due in the future");
        run(&t, 3, json!([task_due("Pump D tomorrow", Some(date(1)))]));
        assert_eq!(counts(&t).next_due, Some(today() + 1));
    }

    #[test]
    fn today_is_the_home_zone_day_and_a_time_today_counts() {
        let t = boot();
        // 2027-01-15 08:00 UTC; nine hours earlier it is still the 14th
        let late = date(0) + "T20:00:00Z";
        let early = date(0) + "T01:00:00Z";
        run(
            &t,
            1,
            json!([
                task_due("Pump A on the 14th", Some(date(-1))),
                task_due("Pump B later today UTC", Some(late)),
                task_due("Pump C earlier today UTC", Some(early)),
            ]),
        );
        let utc = counts(&t);
        assert_eq!(utc.overdue, 2, "the 14th and 01:00 today have passed");
        assert_eq!(utc.due_today, 1, "20:00 today has not");
        let west = flynnos_tickets::computed::utc_day();
        let west: DayFn = Arc::new(move |ms| west(ms - 9 * 3_600_000));
        let schema = t.reader().schema().clone();
        let c = t
            .reader()
            .read(|v, now| sea_counts(v, &*schema, now, &west));
        // home date is the 14th: Pump A is due today, not overdue
        assert_eq!(c.due_today, 1);
        assert_eq!(c.next_due, Some(today() - 1));
    }

    #[test]
    fn counts_from_a_real_ledger() {
        let t = boot();
        assert_eq!(counts(&t), SeaCounts::default());
        let ops = json!([
            {"op":"create","kind":"task","fields":{"subject":"backlog item"}},
            {"op":"create","kind":"task","fields":{"subject":"in progress","status":"doing"}},
            {"op":"create","kind":"task","fields":{"subject":"needs a call","status":"waiting","waiting_on":"owner"}},
            {"op":"create","kind":"task","fields":{"subject":"waiting on a part","status":"waiting","waiting_on":"part"}},
            {"op":"ask","fields":{"subject":"which panel?","choices":["a","b"]}},
            {"op":"create","kind":"question","fields":{"subject":"not asked yet"}},
            {"op":"create","kind":"task","fields":{"subject":"finished"}},
        ]);
        run(&t, 1, ops);
        run(
            &t,
            2,
            json!([{"op":"close","id":"FT-7","expected_version":"v:1"}]),
        );
        let c = counts(&t);
        assert_eq!(
            c,
            SeaCounts {
                open: 6,
                waiting_on_flynn: 2,
                active: 1,
                unanswered_questions: 2,
                ..SeaCounts::default()
            },
            "the finished task is not open; the owner-waiting task and the asked question wait on Flynn"
        );
    }

    fn target(id: &str, state: State, seen: Option<i64>) -> TargetStatus {
        TargetStatus {
            id: id.into(),
            name: format!("{id} name"),
            state,
            why: None,
            failed: None,
            latency_ms: None,
            version: None,
            important: false,
            device: None,
            asset: None,
            last_check_ms: None,
            last_seen_ms: seen,
            last_change_ms: None,
            fails: 0,
        }
    }

    #[test]
    fn the_up_board_becomes_the_up_list_with_off_kept() {
        let board = Board::new();
        board.publish(vec![
            target("nuc", State::Up, Some(5_999)),
            target("nas", State::Off, None),
            target("eg4", State::KeyFailed, Some(-1)),
        ]);
        let list = up_entries(&board.snapshot(), &[]);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].state.as_str(), "up");
        assert_eq!(list[0].last_seen, Some(5));
        assert_eq!(list[1].state.as_str(), "off");
        assert_eq!(list[1].last_seen, None);
        assert_eq!(list[2].state.as_str(), "key_failed");
        assert!(up_entries(&[], &[]).is_empty());
    }

    /// FT-1798: a down always-on device reaches Home Assistant, once.
    #[test]
    fn a_down_device_is_exported_once() {
        let status = |id: &str, state| TargetStatus {
            id: id.into(),
            name: id.into(),
            state,
            why: None,
            failed: None,
            latency_ms: None,
            version: None,
            important: true,
            device: None,
            asset: None,
            last_check_ms: None,
            last_seen_ms: None,
            last_change_ms: None,
            fails: 0,
        };
        let device = |id: &str, targets: &[&str]| WatchedDevice {
            status: status(id, State::Down),
            targets: targets.iter().map(|t| (*t).to_owned()).collect(),
        };
        let list = up_entries(
            &[status("web", State::Off), status("web-2", State::Off)],
            &[device("DV-1", &["web", "web-2"]), device("DV-2", &[])],
        );
        let got: Vec<(&str, State)> = list.iter().map(|e| (e.id.as_str(), e.state)).collect();
        assert_eq!(
            got,
            [
                ("web", State::Down),
                ("web-2", State::Off),
                ("DV-2", State::Down)
            ]
        );

        // a target of that machine answers: it stays as it is
        let board = Board::new();
        let mut web = status("web", State::Up);
        (web.last_check_ms, web.last_seen_ms) = (Some(9), Some(9));
        board.publish(vec![web]);
        board.publish_devices(vec![device("DV-1", &["web"])]);
        let list = up_entries(&board.snapshot(), &board.devices());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, State::Up);
    }

    // ---- per-asset devices (FT-304) and the Install button (FT-310)

    struct Verifier;
    impl flynnos_tron::OwnerVerifier for Verifier {
        fn verify(&self, session: &str, p: &flynnos_tron::OwnerProof) -> bool {
            p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
        }
    }

    fn boot_assets() -> Tron<MemStore> {
        let mut b = flynnos_tron::Plugins::builder();
        b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
            .unwrap();
        b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
            .unwrap();
        Tron::boot(
            MemStore::new(),
            b.build(),
            TronConfig {
                owner_verifier: Some(Arc::new(Verifier)),
                exporter: None,
                devices: None,
            },
            Arc::new(ManualClock::new(1_800_000_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    /// Run ops as the owner (assets are confirmed only by the owner).
    fn owner_run(t: &Tron<MemStore>, n: u32, ops: Value) {
        let cli = Principal::cli("flynn", "cli-1");
        let proof = flynnos_tron::OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli-1".to_vec(),
            signature: b"ok".to_vec(),
        };
        let who = t.owner(&cli, &proof).expect("a valid proof");
        let p = t
            .plan(&who, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        match t.apply(&who, p.n, &format!("k-assets-{n:06}")) {
            Ok(Done::Applied(_)) => {}
            other => panic!("{other:?}"),
        }
    }

    fn facts(t: &Tron<MemStore>) -> Vec<AssetFacts> {
        let off = flynnos_assets::computed::utc();
        t.reader().read(|v, _| asset_facts(v, &off))
    }

    #[test]
    fn only_a_confirmed_asset_with_the_switch_on_is_shown_with_allowlisted_facts() {
        let t = boot_assets();
        owner_run(
            &t,
            1,
            json!([
                {"op":"create","kind":"place","fields":{"name":"Shed","type":"building"}},
                {"op":"create","kind":"asset","fields":{
                    "name":"Test generator","type":"generator","confirm":"confirmed",
                    "make":"Acme","model":"G-2000","show_in_ha":true,
                    "serial":"SN-SECRET-1","notes":"private note"}},
                {"op":"create","kind":"asset","fields":{
                    "name":"Switch off","confirm":"confirmed","show_in_ha":false}},
                {"op":"create","kind":"asset","fields":{
                    "name":"No switch","confirm":"confirmed"}},
                {"op":"create","kind":"asset","fields":{
                    "name":"Unconfirmed","show_in_ha":true}},
            ]),
        );
        owner_run(
            &t,
            2,
            json!([{"op":"add_meter","id":"AS-1","name":"run-hours","unit":"h","kind":"counter"}]),
        );
        owner_run(
            &t,
            22,
            json!([{"op":"add_meter","id":"AS-1","name":"firmware","unit":"text","kind":"text"}]),
        );
        owner_run(
            &t,
            3,
            json!([
                {"op":"record_meter","asset":"AS-1","meter":"run-hours","value":40},
                {"op":"record_meter","asset":"AS-1","meter":"run-hours","value":41.5},
                {"op":"record_meter","asset":"AS-1","meter":"firmware","value":"1.4.2"},
                {"op":"locate","asset":"AS-1","place":"PL-1"},
            ]),
        );
        let f = facts(&t);
        assert_eq!(f.len(), 1, "only the confirmed one with the switch on");
        let a = &f[0];
        assert_eq!(a.id, "AS-1");
        assert_eq!(a.name, "Test generator");
        assert_eq!(a.make.as_deref(), Some("Acme"));
        assert_eq!(a.model.as_deref(), Some("G-2000"));
        assert_eq!(a.lifecycle.as_deref(), Some("in_service"));
        assert_eq!(a.area.as_deref(), Some("Shed"));
        let hours = a.meters.iter().find(|m| m.name == "run-hours").unwrap();
        assert_eq!(hours.value, MeterValue::Number(41.5), "the latest reading");
        assert_eq!(hours.unit.as_deref(), Some("h"));
        assert!(hours.at.is_some());
        // nothing private is in what the daemon hands over
        let all = format!("{f:?}");
        assert!(!all.contains("SN-SECRET") && !all.contains("private note"));
        // and the publisher's allowlist keeps firmware, drops nothing else here
        let clean = flynnos_ha_export::assets::clean(&f);
        assert_eq!(clean[0].meters.len(), 2);
    }

    #[test]
    fn a_reading_of_the_wrong_sort_for_its_meter_is_not_handed_over() {
        let t = boot_assets();
        owner_run(
            &t,
            1,
            json!([{"op":"create","kind":"asset","fields":{
                "name":"Test generator","confirm":"confirmed","show_in_ha":true}}]),
        );
        owner_run(
            &t,
            2,
            json!([{"op":"add_meter","id":"AS-1","name":"alarm-code","unit":"mi","kind":"counter"}]),
        );
        owner_run(
            &t,
            3,
            json!([{"op":"add_meter","id":"AS-1","name":"firmware","unit":"text","kind":"text"}]),
        );
        owner_run(
            &t,
            4,
            json!([
                {"op":"record_meter","asset":"AS-1","meter":"alarm-code","value":4821},
                {"op":"record_meter","asset":"AS-1","meter":"firmware","value":"1.4.2"},
            ]),
        );
        // the meter is later redefined as a text meter: the number already
        // recorded under it must not go out as a text reading's stand-in
        owner_run(
            &t,
            5,
            json!([{"op":"update","id":"AS-1","expected_version":"v:3","set":{"meter_defs":[
                {"name":"alarm-code","unit":"text","kind":"text"},
                {"name":"firmware","unit":"text","kind":"text"},
            ]}}]),
        );
        let f = facts(&t);
        let names: Vec<&str> = f[0].meters.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["firmware"], "{:?}", f[0].meters);
        let all = format!(
            "{:?}{}",
            f,
            flynnos_ha_export::assets::state_json(&flynnos_ha_export::assets::clean(&f)[0])
        );
        assert!(!all.contains("4821") && !all.contains("alarm"), "{all}");
    }

    #[test]
    fn the_switch_comes_off_and_the_asset_is_gone() {
        let t = boot_assets();
        owner_run(
            &t,
            1,
            json!([{"op":"create","kind":"asset","fields":{
                "name":"Test pi","confirm":"confirmed","show_in_ha":true}}]),
        );
        assert_eq!(facts(&t).len(), 1);
        owner_run(
            &t,
            2,
            json!([{"op":"update","id":"AS-1","expected_version":"v:1","set":{"show_in_ha":false}}]),
        );
        assert!(facts(&t).is_empty());
    }

    struct Fake(Mutex<Vec<String>>, Result<String, RunError>);
    impl Runner for Fake {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, RunError> {
            self.0
                .lock()
                .unwrap()
                .push(format!("{program} {}", args.join(" ")));
            self.1.clone()
        }
    }

    #[test]
    fn the_installer_starts_exactly_one_unit_without_waiting() {
        let fake = Arc::new(Fake(Mutex::new(Vec::new()), Ok(String::new())));
        struct Shared(Arc<Fake>);
        impl Runner for Shared {
            fn run(&self, p: &str, a: &[&str]) -> Result<String, RunError> {
                self.0.run(p, a)
            }
        }
        let i = SystemctlInstaller {
            unit: "flynnos-update.service".into(),
            runner: Box::new(Shared(fake.clone())),
        };
        i.start().unwrap();
        assert_eq!(
            *fake.0.lock().unwrap(),
            ["/usr/bin/systemctl start --no-block flynnos-update.service"]
        );
        let bad = SystemctlInstaller {
            unit: "x.service".into(),
            runner: Box::new(Fake(Mutex::new(Vec::new()), Err(RunError::NotFound))),
        };
        assert_eq!(bad.start().unwrap_err(), "systemctl is not available");
    }
}
