//! `[ha_export]`: the Home Assistant status publisher, wired into the
//! service. The publisher itself is the `flynnos-ha-export` crate; this file
//! only feeds it what flynnosd knows (the ledger's ticket counts, RECOGNIZER's
//! apt and backup readings, its own uptime) and gives it the shutdown and
//! the log. Read-only: nothing here writes to the ledger.

use crate::daemon::Runtime;
use crate::health::Status;
use crate::logging;
use flynnos_devices::health::{Board, TargetStatus};
use flynnos_ha_export::collect::Inputs;
use flynnos_ha_export::model::{SeaCounts, UpEntry};
use flynnos_ha_export::mqtt::{Host, Level};
use flynnos_items::model::View;
use flynnos_platform::Shutdown;
use flynnos_tickets::computed::{
    DAY_MS, DayFn, Weights, When, computed, day_number, group_of, lane_of, parse_when,
};
use flynnos_tickets::kinds::{Group, is_ticket};
use serde_json::Value;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Count the Sea for Home Assistant: numbers only, never a ticket's text.
///
/// - open: tickets not closed and not in a finished group;
/// - waiting on Flynn: open tickets in the `needs_flynn` lane (the same lane
///   `brief` lists: `waiting_on = owner`, or a question that was asked);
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
pub fn sea_counts(view: &View, now: i64, day: &DayFn) -> SeaCounts {
    let mut c = SeaCounts::default();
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
        if lane_of(view, it) == Some("needs_flynn") {
            c.waiting_on_flynn += 1;
        }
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
}

impl Inputs for DaemonInputs {
    fn sea_counts(&self) -> Option<SeaCounts> {
        Some(
            self.rt_tron
                .read(|view, now| sea_counts(view, now, &self.day)),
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
        up_entries(&self.up.snapshot())
    }
}

/// The Up board as the publisher's list: one entry per target, in the
/// board's own words (`State::as_str`). A switched-off target stays on the
/// list as `off`. Ids are made safe later, in the publisher.
fn up_entries(board: &[TargetStatus]) -> Vec<UpEntry> {
    board
        .iter()
        .map(|t| UpEntry {
            id: t.id.clone(),
            name: t.name.clone(),
            state: t.state,
            last_seen: t.last_seen_ms.map(|ms| ms.div_euclid(1000)),
        })
        .collect()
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
        day: Arc::new(move |ms| zone.date(ms)),
        rt_tron: rt.tron.reader(),
        status: Arc::clone(&rt.status),
        system,
        up: rt.up.clone(),
    };
    let version = env!("CARGO_PKG_VERSION");
    let collector = flynnos_ha_export::Collector::new(Box::new(inputs), version);
    let host = Arc::new(DaemonHost {
        shutdown: rt.shutdown.clone(),
    });
    let handles = flynnos_ha_export::mqtt::start(cfg.clone(), collector, version, host)?;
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
        t.reader().read(|v, now| sea_counts(v, now, &day))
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
        let c = t.reader().read(|v, now| sea_counts(v, now, &west));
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
        let list = up_entries(&board.snapshot());
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].state.as_str(), "up");
        assert_eq!(list[0].last_seen, Some(5));
        assert_eq!(list[1].state.as_str(), "off");
        assert_eq!(list[1].last_seen, None);
        assert_eq!(list[2].state.as_str(), "key_failed");
        assert!(up_entries(&[]).is_empty());
    }
}
