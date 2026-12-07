//! `[ha_export]`: the Home Assistant status publisher, wired into the
//! service. The publisher itself is the `flynnos-ha-export` crate; this file
//! only feeds it what flynnosd knows (the ledger's ticket counts, RECOGNIZER's
//! apt and backup readings, its own uptime) and gives it the shutdown and
//! the log. Read-only: nothing here writes to the ledger.

use crate::daemon::Runtime;
use crate::health::Status;
use crate::logging;
use flynnos_ha_export::collect::Inputs;
use flynnos_ha_export::model::SeaCounts;
use flynnos_ha_export::mqtt::{Host, Level};
use flynnos_items::model::View;
use flynnos_platform::Shutdown;
use flynnos_tickets::computed::{group_of, lane_of};
use flynnos_tickets::kinds::{Group, is_ticket};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Count the Sea for Home Assistant: numbers only, never a ticket's text.
///
/// - open: tickets not closed and not in a finished group;
/// - waiting on Flynn: open tickets in the `needs_flynn` lane (the same lane
///   `brief` lists: `waiting_on = owner`, or a question that was asked);
/// - active: open tickets in the active group (doing, exploring, discussing);
/// - unanswered questions: open questions with no `answer` (TK-015's meaning).
pub fn sea_counts(view: &View) -> SeaCounts {
    let mut c = SeaCounts::default();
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
    }
    c
}

/// Milliseconds since the epoch to whole seconds.
fn secs(ms: u64) -> i64 {
    (ms / 1000) as i64
}

struct DaemonInputs {
    rt_tron: flynnos_items::ItemReader<disc_store_file::FileStore>,
    status: Arc<Status>,
    system: Arc<recognizer::SystemStatus>,
}

impl Inputs for DaemonInputs {
    fn sea_counts(&self) -> Option<SeaCounts> {
        Some(self.rt_tron.read(|view, _| sea_counts(view)))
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

    // up_list: the F-046 Up list is not merged yet (PRs 267 to 271). When it
    // is, return one `UpEntry` per device or plugin here.
}

struct DaemonHost {
    shutdown: Shutdown,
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
    let inputs = DaemonInputs {
        rt_tron: rt.tron.reader(),
        status: Arc::clone(&rt.status),
        system,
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

    #[test]
    fn counts_from_a_real_ledger() {
        let t = boot();
        assert_eq!(t.reader().read(|v, _| sea_counts(v)), SeaCounts::default());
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
        let c = t.reader().read(|v, _| sea_counts(v));
        assert_eq!(
            c,
            SeaCounts {
                open: 6,
                waiting_on_flynn: 2,
                active: 1,
                unanswered_questions: 2,
            },
            "the finished task is not open; the owner-waiting task and the asked question wait on Flynn"
        );
    }
}
