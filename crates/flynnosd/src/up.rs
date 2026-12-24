//! "Up": the health runner (docs/design/plugins.md, F-046).
//!
//! One thread checks every enabled `[[target]]` on its schedule with the
//! checks of `flynnos_devices::health`, keeps the latest results on the
//! [`Board`] (what `get @health` and PORTAL read) and records what changed:
//!
//! - a **transition** (Up to Down and so on) is a text reading `health` on the
//!   target's asset, and a line in the service log. A probe that changes
//!   nothing is not recorded.
//! - **last seen** is on the board; the asset is made, unconfirmed, the first
//!   time a target answers, and its `import.seen_at` is not rewritten after
//!   that (it would show every agent a change on each restart).
//! - an **important** target bad for too long raises one question in
//!   "waiting on Flynn"; it is dropped when the target is Up again.
//!
//! Recording never stops checking: a ledger error is logged and the loop goes on.

use crate::logging;
use flynnos_assets::computed::text;
use flynnos_devices::Hub;
use flynnos_devices::health::{
    Board, Checks, Effect, Level, Monitor, Reach, State, TargetConfig, TargetStatus, evaluate,
};
use flynnos_items::ids::display;
use flynnos_platform::Shutdown;
use flynnos_tron::{ApplyErr, Done, Principal, Tron};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The agent name the runner writes as.
pub const AGENT: &str = "up";
/// The `import.source` of the assets the runner makes.
pub const SOURCE: &str = "up";
/// The text meter transitions are recorded on.
pub const METER_HEALTH: &str = "health";
/// The text meter a pinned asset's last seen is recorded on.
const METER_LAST_SEEN: &str = "last-seen";
/// A pinned asset gets a new last-seen reading at most this often (FT-1470):
/// each one is a permanent record and a change to the asset.
const LAST_SEEN_EVERY_S: u64 = 86_400;
/// The words before the epoch in a last-seen reading.
const ANSWERED_AT: &str = "answered at ";

/// Where effects go. The ledger one is [`LedgerSink`]; tests use a recorder.
pub trait Sink {
    /// Write the effects. `false`: a [`Effect::Raise`] among them was not
    /// written, so it must be raised again.
    fn apply(&mut self, targets: &BTreeMap<String, TargetConfig>, fx: &[Effect]) -> bool;
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Run every due check once and apply what changed. Returns how many ran.
pub fn step(
    monitor: &mut Monitor,
    hub: Option<&Hub>,
    reach: &dyn Reach,
    sink: &mut dyn Sink,
    board: &Board,
    now: i64,
) -> usize {
    let due = monitor.due(now);
    let timeout = Duration::from_millis(monitor.up_config().timeout_ms);
    let map: BTreeMap<String, TargetConfig> =
        due.iter().map(|(_, c)| (c.id.clone(), c.clone())).collect();
    for (i, cfg) in &due {
        let checks = cfg
            .device
            .as_deref()
            .and_then(|d| hub.and_then(|h| h.checks(d, now)));
        let r = evaluate(
            cfg,
            timeout,
            reach,
            checks.as_ref().map(|c| c as &dyn Checks),
        );
        let fx = monitor.record(*i, r, now);
        for e in &fx {
            log_effect(e);
        }
        if !sink.apply(&map, &fx) {
            monitor.raise_failed(*i);
        }
    }
    board.publish(monitor.status());
    due.len()
}

fn log_effect(e: &Effect) {
    match e {
        Effect::Transition {
            id, from, to, why, ..
        } => logging::info(
            "up: state changed",
            &[
                ("target", id),
                ("from", from.as_str()),
                ("to", to.as_str()),
                ("why", why.as_deref().unwrap_or("")),
            ],
        ),
        Effect::Raise { id, state, .. } => logging::warn(
            "up: important target is down, asking Flynn",
            &[("target", id), ("state", state.as_str())],
        ),
        Effect::Clear { id, .. } => logging::info("up: target is back", &[("target", id)]),
        Effect::Seen { .. } => {}
    }
}

/// Start the runner. With no enabled target there is nothing to run: the
/// board is filled once (everything Off) and no thread starts.
pub fn spawn(
    mut monitor: Monitor,
    hub: Option<Arc<Hub>>,
    reach: Arc<dyn Reach>,
    mut sink: Box<dyn Sink + Send>,
    board: Board,
    shutdown: Shutdown,
) -> Option<JoinHandle<()>> {
    board.publish(monitor.status());
    monitor.next_due_ms()?;
    let h = std::thread::Builder::new()
        .name("up".into())
        .spawn(move || {
            while !shutdown.is_requested() {
                let now = now_ms();
                step(
                    &mut monitor,
                    hub.as_deref(),
                    &*reach,
                    &mut *sink,
                    &board,
                    now,
                );
                let wait = monitor
                    .next_due_ms()
                    .map(|d| (d - now_ms()).clamp(200, 5_000) as u64)
                    .unwrap_or(5_000);
                if shutdown.sleep(Duration::from_millis(wait)) {
                    break;
                }
            }
        });
    match h {
        Ok(h) => Some(h),
        Err(e) => {
            logging::error("up: cannot start the checker", &[("error", &e.to_string())]);
            None
        }
    }
}

// ----------------------------------------------------------- the device list

/// The ready SSH devices marked always on, as (id, name) (FT-1798).
pub fn always_on(v: &flynnos_items::model::View) -> Vec<(String, String)> {
    let mut out: Vec<(u64, String)> = v
        .items
        .values()
        .filter(|i| {
            let text = |f: &str| i.fields.get(f).and_then(Value::as_str).unwrap_or("");
            i.kind == "device"
                && i.closed.is_none()
                && !i.voided
                && text("state") == "ready"
                && text("reach") != "screen"
                && i.fields.get("always_on") == Some(&Value::Bool(true))
        })
        .map(|i| {
            let name = i.fields.get("name").and_then(Value::as_str).unwrap_or("");
            (i.id, name.to_owned())
        })
        .collect();
    out.sort();
    out.into_iter().map(|(id, n)| (display(id), n)).collect()
}

/// The monitor's question about a silent target (FT-1798): is it a listed
/// device that does not answer either? Then it is Off, and [`DeviceJudge`]
/// speaks for it if it is always on. No match, a doubtful one, or a device
/// that does answer (so the port alone is silent) leaves it Down.
pub fn switched_off<S>(
    tron: Arc<Tron<S>>,
    reach: Arc<flynnos_devices::reach::Reach>,
    now: impl Fn() -> i64 + Send + 'static,
) -> flynnos_devices::health::SilentOff
where
    S: disc::Store + Send + Sync + 'static,
    S::Error: std::fmt::Debug,
{
    Box::new(move |cfg| {
        let listed = tron
            .reader()
            .read(|v, _| flynnos_mcp::reach::listed_at(v, &cfg.host));
        listed.is_some_and(|m| reach.find(&m, now()).is_none())
    })
}

/// Judges the always-on devices after each look: asks Flynn once when one is
/// down, drops the question when it answers, and puts the down ones on the
/// [`Board`] for Home. A device not marked is never asked about.
#[derive(Default)]
pub struct DeviceJudge {
    asked: BTreeSet<String>,
}

impl DeviceJudge {
    pub fn judge(
        &mut self,
        marked: &[(String, String)],
        reach: &flynnos_devices::reach::Reach,
        sink: &mut dyn Sink,
        board: &Board,
        now: i64,
    ) {
        let none = BTreeMap::new();
        // one no longer marked (or listed): its question goes
        let gone: Vec<String> = self
            .asked
            .iter()
            .filter(|a| !marked.iter().any(|(id, _)| id == *a))
            .cloned()
            .collect();
        for id in gone {
            self.asked.remove(&id);
            let clear = Effect::Clear {
                name: id.clone(),
                id,
                to: State::Off,
            };
            sink.apply(&none, &[clear]);
        }
        let mut down = Vec::new();
        for (id, name) in marked {
            if let Some(since) = reach.down_since(id, now) {
                let seen_ms = reach.seen(id).map(|s| s.at_ms);
                down.push(TargetStatus {
                    id: id.clone(),
                    name: name.clone(),
                    state: State::Down,
                    why: Some("it does not answer".into()),
                    failed: Some(Level::Reachable),
                    latency_ms: None,
                    version: None,
                    important: true,
                    device: None,
                    asset: None,
                    last_check_ms: seen_ms,
                    last_seen_ms: None,
                    last_change_ms: Some(since),
                    fails: 0,
                });
                if !self.asked.contains(id) {
                    let raise = Effect::Raise {
                        id: id.clone(),
                        name: name.clone(),
                        state: State::Down,
                        why: None,
                        since_ms: since,
                    };
                    log_effect(&raise);
                    if sink.apply(&none, &[raise]) {
                        self.asked.insert(id.clone());
                    }
                }
            } else if reach.seen(id).is_some_and(|s| s.up) {
                // also closes one raised before a restart
                self.asked.remove(id);
                let clear = Effect::Clear {
                    id: id.clone(),
                    name: name.clone(),
                    to: State::Up,
                };
                sink.apply(&none, &[clear]);
            }
        }
        board.publish_devices_down(down);
    }
}

// ----------------------------------------------------------------- ledger

/// Writes the runner's records through TRON, as the `up` connector.
pub struct LedgerSink<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    who: Principal,
    keys: AtomicU64,
    tag: String,
}

struct Fail {
    codes: Vec<&'static str>,
    text: String,
}

impl<S: disc::Store> LedgerSink<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>, session: &str) -> LedgerSink<S> {
        LedgerSink {
            tron,
            who: Principal::connector(AGENT, session),
            keys: AtomicU64::new(0),
            tag: session.to_owned(),
        }
    }

    fn run(&self, ops: Value) -> Result<flynnos_items::store::Committed, Fail> {
        let n = self.keys.fetch_add(1, Ordering::SeqCst);
        let key = format!("up-{}-{n}", self.tag);
        let planned = self.tron.plan(&self.who, &ops, None).map_err(|r| Fail {
            codes: r.problems.iter().map(|p| p.code).collect(),
            text: format!("refused: {:?}", r.problems),
        })?;
        match self.tron.apply(&self.who, planned.n, &key) {
            Ok(Done::Applied(a)) => Ok(a.committed),
            Ok(_) => Err(Fail {
                codes: vec![],
                text: "already applied".into(),
            }),
            Err(ApplyErr::Failed { failure, .. }) => Err(Fail {
                codes: failure.problems.iter().map(|p| p.code).collect(),
                text: format!("{}: {}", failure.code, failure.message),
            }),
            Err(e) => Err(Fail {
                codes: vec![],
                text: format!("{e:?}"),
            }),
        }
    }

    /// The live asset made for (or pinned to) a target.
    fn asset_of(&self, cfg: &TargetConfig) -> Option<String> {
        if let Some(a) = &cfg.asset {
            return Some(a.clone());
        }
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == "asset" && !i.voided)
                .find(|i| {
                    i.fields.get("import").is_some_and(|m| {
                        m["source"] == SOURCE && m["external_id"] == cfg.id.as_str()
                    })
                })
                .map(|i| display(i.id))
        })
    }

    fn seen(&self, cfg: &TargetConfig, at_ms: i64) -> Result<(), Fail> {
        if let Some(a) = &cfg.asset {
            // a pinned asset: a text reading, since an import would make another
            let at = (at_ms / 1000).max(0) as u64;
            if self
                .last_seen_written(a)
                .is_some_and(|w| at.abs_diff(w) < LAST_SEEN_EVERY_S)
            {
                return Ok(());
            }
            return self.reading(a, METER_LAST_SEEN, &format!("{ANSWERED_AT}{at}"));
        }
        // The asset already exists: leave it alone. Its import stamp holds
        // the first answer, and rewriting only `seen_at` on every restart
        // would tell every agent session the asset changed (FT-377). Last
        // seen lives on the Up board.
        if self.asset_of(cfg).is_some() {
            return Ok(());
        }
        self.run(json!([{
            "op": "import_asset",
            "source": SOURCE,
            "external_id": cfg.id,
            "fields": {"name": cfg.name, "type": "computer"},
        }]))
        .map(|_| ())
    }

    /// The time (epoch s) the asset's last written last-seen reading holds.
    /// Read from the ledger, so a restart does not write again. Not the
    /// largest time: one from a bad clock would stay it (FT-1719).
    fn last_seen_written(&self, asset: &str) -> Option<u64> {
        self.tron.reader().read(|v, _| {
            flynnos_assets::computed::readings(v)
                .filter(|r| {
                    text(r, "asset") == Some(asset) && text(r, "meter") == Some(METER_LAST_SEEN)
                })
                .filter_map(|r| text(r, "value")?.strip_prefix(ANSWERED_AT)?.parse().ok())
                // by number: the last one written
                .last()
        })
    }

    /// A text reading; the meter is added the first time.
    fn reading(&self, asset: &str, meter: &str, text: &str) -> Result<(), Fail> {
        let text: String = text.chars().take(190).collect();
        let rec = json!([{"op": "record_meter", "asset": asset, "meter": meter, "value": text}]);
        match self.run(rec.clone()) {
            Err(f) if f.codes.contains(&"not_found") => {
                self.run(json!([{"op": "add_meter", "id": asset, "name": meter,
                    "unit": "text", "kind": "text"}]))?;
                self.run(rec).map(|_| ())
            }
            other => other.map(|_| ()),
        }
    }

    /// The open question raised for a target, as (id, version).
    fn open_question(&self, id: &str) -> Option<(String, u32)> {
        let marker = marker(id);
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == "question" && !i.voided && i.closed.is_none())
                .find(|i| {
                    i.fields
                        .get("subject")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.ends_with(&marker))
                })
                .map(|i| (display(i.id), i.version))
        })
    }

    fn one(&self, targets: &BTreeMap<String, TargetConfig>, e: &Effect) -> Result<(), Fail> {
        match e {
            Effect::Seen { id, .. } => match targets.get(id) {
                Some(cfg) => self.seen(cfg, e_at(e)),
                None => Ok(()),
            },
            Effect::Transition {
                id,
                from,
                to,
                why,
                record,
                ..
            } => {
                let Some(cfg) = targets.get(id) else {
                    return Ok(());
                };
                // Up again: close a question left open, also one raised before
                // a restart (the new monitor never raised it, so it sends no
                // Clear for it)
                // Off: silence that is no fault (FT-1798) drops one too
                if matches!(to, State::Up | State::Off) {
                    self.close_question(id, *to)?;
                }
                // a flapping target gets one reading per window
                if !*record {
                    return Ok(());
                }
                // the asset exists once the target has answered; a target that
                // was never seen has no asset to record on (the log has it)
                let Some(asset) = self.asset_of(cfg) else {
                    return Ok(());
                };
                let mut t = format!("{} -> {}", from.as_str(), to.as_str());
                if let Some(w) = why {
                    t.push_str(": ");
                    t.push_str(w);
                }
                self.reading(&asset, METER_HEALTH, &t)
            }
            Effect::Raise {
                id,
                name,
                state,
                why,
                ..
            } => {
                if self.open_question(id).is_some() {
                    return Ok(());
                }
                let subject = question_subject(id, name, state.word(), why.as_deref());
                self.run(json!([{"op": "ask", "fields": {
                    "subject": subject,
                    "choices": ["I will look at it", "Leave it for now"],
                    "recommendation": "I will look at it",
                }}]))
                .map(|_| ())
            }
            Effect::Clear { id, to, .. } => self.close_question(id, *to),
        }
    }

    /// Drop the open question raised for a target, if there is one. The reason
    /// says what it is now: "Up again" only when it is Up.
    fn close_question(&self, id: &str, now: State) -> Result<(), Fail> {
        let reason = close_reason(now);
        match self.open_question(id) {
            Some((q, v)) => self
                .run(
                    json!([{"op": "close", "id": q, "expected_version": format!("v:{v}"),
                    "status": "dropped", "reason": reason}]),
                )
                .map(|_| ()),
            None => Ok(()),
        }
    }
}

/// Why a question about a target is dropped, by what the target is now.
pub fn close_reason(now: State) -> &'static str {
    match now {
        State::Up => "it is Up again",
        State::Updating => "it is updating",
        _ => "it is no longer a problem",
    }
}

fn e_at(e: &Effect) -> i64 {
    match e {
        Effect::Seen { at_ms, .. } | Effect::Transition { at_ms, .. } => *at_ms,
        _ => 0,
    }
}

/// Ends the subject of a question the runner raised, so it can find it again
/// (also after a restart, so a restart does not ask twice).
fn marker(id: &str) -> String {
    format!(" (up:{id})")
}

/// A ticket subject is at most 80 characters: the marker always stays (the
/// open question is found by it) and the words before it are cut to fit.
fn question_subject(id: &str, name: &str, word: &str, why: Option<&str>) -> String {
    let mut subject = format!("{name} is {word}");
    if let Some(w) = why {
        subject.push_str(&format!(": {w}"));
    }
    let m = marker(id);
    let room = 80usize.saturating_sub(m.chars().count());
    format!("{}{m}", subject.chars().take(room).collect::<String>())
}

impl<S: disc::Store + Send + Sync> Sink for LedgerSink<S>
where
    S::Error: std::fmt::Debug,
{
    fn apply(&mut self, targets: &BTreeMap<String, TargetConfig>, fx: &[Effect]) -> bool {
        let mut raised = true;
        for e in fx {
            // the asset is made by the first "seen"; keep that order
            if let Err(f) = self.one(targets, e) {
                logging::warn("up: could not record", &[("error", &f.text)]);
                raised &= !matches!(e, Effect::Raise { .. });
            }
        }
        raised
    }
}

#[cfg(test)]
mod subject_tests {
    use super::*;

    #[test]
    fn a_long_name_keeps_the_marker_inside_80() {
        let name = "n".repeat(300);
        let s = question_subject("web-1", &name, "down", Some(&"w".repeat(300)));
        assert_eq!(s.chars().count(), 80);
        assert!(s.ends_with(&marker("web-1")));
        let short = question_subject("web-1", "web", "down", None);
        assert_eq!(short, "web is down (up:web-1)");
    }
}
