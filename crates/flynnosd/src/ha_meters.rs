//! `[[ha_read.meter]]`: Home Assistant run-time counters written as
//! maintenance meter readings ("hours nobody typed", Portal stage 10).
//!
//! `flynnos_ha_read::meters` decides, as pure code, whether one sample of one
//! entity becomes a reading. This file gives it the rest: the latest values
//! (the same [`Tiles`] the Portal reads, so the allowlist and the freshness
//! rule are shared, RL-16 and RL-62), a once-a-minute thread, and the ledger.
//!
//! The ledger side:
//!
//! - **read**: the meter's latest uncorrected reading (value and when), so a
//!   restart knows what was already written and nothing is written twice;
//! - **write**: one `record_meter` through TRON as the `ha` **connector**, so
//!   the ledger stamps it `outside` and a person's reading is never replaced.
//!   `source` is `{"type":"ha","ref":<entity id>}`. The reading is a new row,
//!   never an edit, and a reading is never corrected or voided from here.
//!
//! A refused write (the asset or the meter is not there, the unit does not
//! match) is logged once and the meter rests for [`PARK_MS`], then tries
//! again, so fixing the asset needs no restart and a permanent mistake is one
//! log line, not one a minute. No log line carries a value from Home
//! Assistant.

use crate::daemon::Runtime;
use crate::logging;
use flynnos_assets::computed::{self, OffsetFn};
use flynnos_ha_read::meters::{self, Decision, LedgerLast, MeterState, Reason, Sample};
use flynnos_ha_read::{Level, MeterCfg, Tiles};
use flynnos_platform::HomeZone;
use flynnos_tron::{ApplyErr, Done, Principal, Tron};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The connector the readings are written as.
pub const AGENT: &str = "ha";
/// How often every meter looks at its entity. Readings come at most every
/// `every_min` (15 or more), so a minute is plenty.
pub const EVERY: Duration = Duration::from_secs(60);
/// How long a meter rests after the ledger refused its reading.
pub const PARK_MS: i64 = 6 * 3_600_000;
/// The longest ledger complaint kept in a log line.
const ERROR_MAX: usize = 300;

/// What the meters need of the ledger. [`TronLedger`] is the real one.
pub trait Ledger {
    /// The latest uncorrected reading of the meter; `None` when it has none
    /// (or the asset or meter is not there, or the value is not a number).
    fn latest(&self, cfg: &MeterCfg) -> Option<LedgerLast>;
    /// Write one reading of `value` (already scaled). The error is the
    /// ledger's reason, in words, and never carries Home Assistant's text.
    fn record(&self, cfg: &MeterCfg, value: f64) -> Result<(), String>;
}

/// The ledger through TRON.
pub struct TronLedger<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    who: Principal,
    off: OffsetFn,
    keys: AtomicU64,
    tag: String,
}

impl<S: disc::Store> TronLedger<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>, session: &str, zone: HomeZone) -> TronLedger<S> {
        TronLedger {
            tron,
            who: Principal::connector(AGENT, session),
            off: Arc::new(move |ms| zone.offset_seconds(ms)),
            keys: AtomicU64::new(0),
            tag: session.to_owned(),
        }
    }
}

fn say(problems: &[flynnos_items::schema::Problem]) -> String {
    let text = problems
        .iter()
        .map(|p| format!("{}: {}", p.code, p.message))
        .collect::<Vec<_>>()
        .join("; ");
    text.chars().take(ERROR_MAX).collect()
}

impl<S: disc::Store + Send + Sync> Ledger for TronLedger<S>
where
    S::Error: std::fmt::Debug,
{
    fn latest(&self, cfg: &MeterCfg) -> Option<LedgerLast> {
        let asset = computed::ref_id(&cfg.asset, "AS")?;
        self.tron.reader().read(|v, _| {
            let r = computed::latest(v, asset, &cfg.meter, &self.off)?;
            Some(LedgerLast {
                value: r.fields.get("value")?.as_f64()?,
                at_ms: computed::reading_at(r, &self.off),
            })
        })
    }

    fn record(&self, cfg: &MeterCfg, value: f64) -> Result<(), String> {
        let n = self.keys.fetch_add(1, Ordering::SeqCst);
        let key = format!("ha-meter-{}-{n}", self.tag);
        let mut op = json!({
            "op": "record_meter",
            "asset": cfg.asset,
            "meter": cfg.meter,
            "value": meters::json_value(value),
            "source": {"type": "ha", "ref": cfg.entity},
            "note": format!("Home Assistant entity {}", cfg.entity),
        });
        if let Some(u) = &cfg.unit {
            op["unit"] = Value::String(u.clone());
        }
        match self.tron.apply_inline(&self.who, &json!([op]), &key) {
            Ok(Done::Applied(_)) => Ok(()),
            Ok(_) => Err("the ledger took it for a repeat".into()),
            Err(ApplyErr::Refused(r)) => Err(say(&r.problems)),
            Err(ApplyErr::Failed { failure, .. }) => {
                let text = format!("{}: {}", failure.code, failure.message);
                Err(text.chars().take(ERROR_MAX).collect())
            }
            Err(e) => Err(format!("{e:?}").chars().take(ERROR_MAX).collect()),
        }
    }
}

struct Slot {
    cfg: MeterCfg,
    state: MeterState,
    /// The ledger refused a reading: do not try before this instant (ms).
    parked_until: Option<i64>,
    /// The refusal already logged, so the same one is not logged again.
    refused: Option<String>,
    /// The loud skip reason already logged.
    said: Option<Reason>,
}

/// Every configured meter, and the ledger they write to.
pub struct Meters<L: Ledger> {
    slots: Vec<Slot>,
    ledger: L,
}

fn who(cfg: &MeterCfg) -> String {
    format!("{} on {} {}", cfg.entity, cfg.asset, cfg.meter)
}

impl<L: Ledger> Meters<L> {
    pub fn new(cfgs: &[MeterCfg], ledger: L) -> Meters<L> {
        Meters {
            slots: cfgs
                .iter()
                .map(|c| Slot {
                    cfg: c.clone(),
                    state: MeterState::default(),
                    parked_until: None,
                    refused: None,
                    said: None,
                })
                .collect(),
            ledger,
        }
    }

    /// Is this entity's meter resting after a refused write at `now`?
    pub fn is_parked(&self, entity: &str, now: i64) -> bool {
        self.slots
            .iter()
            .find(|s| s.cfg.entity == entity)
            .is_some_and(|s| s.parked_until.is_some_and(|t| now < t))
    }

    /// Look at every meter's entity once. Returns the readings written.
    /// `log` gets one line for what a person should know, never a value from
    /// Home Assistant.
    pub fn tick(&mut self, tiles: &Tiles, now: i64, log: &dyn Fn(Level, &str)) -> usize {
        let mut written = 0;
        for s in &mut self.slots {
            if s.parked_until.is_some_and(|t| now < t) {
                continue;
            }
            let latest = tiles.latest(&s.cfg.entity, now);
            let sample = Sample {
                state: latest.as_ref().map(|l| l.state.as_str()),
                fresh: latest.as_ref().is_some_and(|l| l.fresh),
            };
            // an unusable sample is skipped without asking the ledger
            let decision = match meters::value_of(sample, &s.cfg) {
                Err(r) => Decision::Skip(r),
                Ok(_) => {
                    s.state.ledger_last = self.ledger.latest(&s.cfg);
                    meters::step(&mut s.state, sample, now, &s.cfg)
                }
            };
            match decision {
                Decision::Record { value } => match self.ledger.record(&s.cfg, value) {
                    Ok(()) => {
                        s.state.recorded(value, now);
                        s.parked_until = None;
                        s.refused = None;
                        s.said = None;
                        written += 1;
                        log(
                            Level::Info,
                            &format!("ha meters: wrote a reading ({})", who(&s.cfg)),
                        );
                    }
                    Err(e) => {
                        s.parked_until = Some(now.saturating_add(PARK_MS));
                        if s.refused.as_deref() != Some(e.as_str()) {
                            log(
                                Level::Warn,
                                &format!(
                                    "ha meters: the ledger refused a reading ({}); trying again in {} hours: {e}",
                                    who(&s.cfg),
                                    PARK_MS / 3_600_000
                                ),
                            );
                            s.refused = Some(e);
                        }
                    }
                },
                Decision::Skip(r) => {
                    if r.worth_a_log_line() {
                        if s.said != Some(r) {
                            log(
                                Level::Warn,
                                &format!(
                                    "ha meters: no reading written ({}): {}",
                                    who(&s.cfg),
                                    r.as_str()
                                ),
                            );
                            s.said = Some(r);
                        }
                    } else if matches!(r, Reason::BelowStep | Reason::TooSoon | Reason::Seeding) {
                        // the value is ordinary again
                        s.said = None;
                    }
                }
            }
        }
        written
    }
}

/// Start the thread that writes the readings; none when no meter is
/// configured. The service runs on without it if it cannot start.
pub fn start(rt: &Runtime) -> Option<JoinHandle<()>> {
    let cfgs = &rt.config.ha_read.meters;
    if cfgs.is_empty() {
        return None;
    }
    let ledger = TronLedger::new(
        Arc::clone(&rt.tron),
        &format!("ha-meters-{}", crate::up::now_ms()),
        rt.config.time_zone.clone(),
    );
    let mut meters = Meters::new(cfgs, ledger);
    let tiles = Arc::clone(&rt.tiles);
    let shutdown = rt.shutdown.clone();
    let log = |level: Level, msg: &str| match level {
        Level::Info => logging::info(msg, &[]),
        Level::Warn => logging::warn(msg, &[]),
        Level::Error => logging::error(msg, &[]),
    };
    let spawned = std::thread::Builder::new()
        .name("ha-meters".into())
        .spawn(move || {
            // sleep first: the reader needs a moment to connect and subscribe
            while !shutdown.sleep(EVERY) {
                meters.tick(&tiles, crate::up::now_ms(), &log);
            }
        });
    match spawned {
        Ok(h) => {
            logging::info(
                "home assistant meters on",
                &[("meters", &cfgs.len().to_string())],
            );
            Some(h)
        }
        Err(e) => {
            logging::error("home assistant meters off", &[("error", &e.to_string())]);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_ha_read::{HaRead, Link};
    use std::cell::RefCell;

    const T0: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;
    const ENTITY: &str = "sensor.example_runtime";

    fn cfg() -> HaRead {
        flynnos_ha_read::config::parse(
            format!(
                "enabled = true\nhost = \"ha.example\"\nport = 80\ntoken_file = \"/etc/t\"\n\
                 [[meter]]\nentity = \"{ENTITY}\"\nasset = \"AS-1\"\nmeter = \"runtime\"\nunit = \"h\"\n"
            )
            .parse::<toml::Table>()
            .unwrap(),
        )
        .unwrap()
    }

    /// A live link that has just been heard from, carrying `state`.
    fn tiles_with(state: &str, now: i64) -> Tiles {
        let t = Tiles::new(&cfg());
        t.set_link(Link::Up);
        t.heard(now);
        set(&t, state);
        t
    }

    fn set(t: &Tiles, state: &str) {
        t.apply_event(&json!({"a": {ENTITY: {"s": state, "a": {}, "lu": 1_800_000_000.0}}}));
    }

    /// Records every call; answers from `last`, refuses with `refuse`.
    #[derive(Default)]
    struct Fake {
        last: RefCell<Option<LedgerLast>>,
        refuse: RefCell<Option<String>>,
        asked: RefCell<usize>,
        wrote: RefCell<Vec<f64>>,
    }

    impl Ledger for &Fake {
        fn latest(&self, _: &MeterCfg) -> Option<LedgerLast> {
            *self.asked.borrow_mut() += 1;
            *self.last.borrow()
        }
        fn record(&self, _: &MeterCfg, value: f64) -> Result<(), String> {
            if let Some(e) = self.refuse.borrow().clone() {
                return Err(e);
            }
            self.wrote.borrow_mut().push(value);
            *self.last.borrow_mut() = Some(LedgerLast { value, at_ms: T0 });
            Ok(())
        }
    }

    fn meters(f: &Fake) -> Meters<&Fake> {
        Meters::new(&cfg().meters, f)
    }

    /// Runs one tick and returns the log lines.
    fn tick(m: &mut Meters<&Fake>, t: &Tiles, now: i64) -> Vec<(Level, String)> {
        let lines = RefCell::new(Vec::new());
        m.tick(t, now, &|l, s| lines.borrow_mut().push((l, s.to_owned())));
        lines.into_inner()
    }

    #[test]
    fn an_unusable_sample_never_asks_or_writes() {
        let f = Fake::default();
        let mut m = meters(&f);
        // nothing from Home Assistant yet
        let t = Tiles::new(&cfg());
        assert!(tick(&mut m, &t, T0).is_empty());
        for s in ["unavailable", "unknown", "abc"] {
            set(&t, s);
            t.set_link(Link::Up);
            t.heard(T0);
            tick(&mut m, &t, T0);
        }
        // a number, but the link went quiet
        set(&t, "500");
        assert!(tick(&mut m, &t, T0 + 10 * MIN).is_empty());
        assert_eq!(*f.asked.borrow(), 0, "the ledger is not read for these");
        assert!(f.wrote.borrow().is_empty());
    }

    #[test]
    fn a_usable_sample_is_written_once_and_the_window_holds_the_next() {
        let f = Fake::default();
        let mut m = meters(&f);
        let t = tiles_with("100", T0);
        let lines = tick(&mut m, &t, T0);
        assert_eq!(*f.wrote.borrow(), vec![100.0]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0, Level::Info);
        // a bigger value a minute later is inside the window
        set(&t, "130");
        t.heard(T0 + MIN);
        assert!(tick(&mut m, &t, T0 + MIN).is_empty());
        assert_eq!(*f.wrote.borrow(), vec![100.0]);
        // an hour on it is a reading
        t.heard(T0 + 61 * MIN);
        tick(&mut m, &t, T0 + 61 * MIN);
        assert_eq!(*f.wrote.borrow(), vec![100.0, 130.0]);
    }

    #[test]
    fn a_value_that_went_down_is_logged_once_until_it_is_ordinary_again() {
        let f = Fake::default();
        *f.last.borrow_mut() = Some(LedgerLast {
            value: 500.0,
            at_ms: T0 - 600 * MIN,
        });
        let mut m = meters(&f);
        let t = tiles_with("3", T0);
        assert_eq!(tick(&mut m, &t, T0).len(), 1, "said once");
        for i in 1..20 {
            t.heard(T0 + i * MIN);
            assert!(tick(&mut m, &t, T0 + i * MIN).is_empty(), "not again");
        }
        assert!(f.wrote.borrow().is_empty());
        // back above the ledger: no line, and a later reset is said again
        set(&t, "500");
        t.heard(T0 + 30 * MIN);
        tick(&mut m, &t, T0 + 30 * MIN);
        set(&t, "2");
        t.heard(T0 + 31 * MIN);
        assert_eq!(tick(&mut m, &t, T0 + 31 * MIN).len(), 1, "said again");
    }

    #[test]
    fn a_refused_write_is_one_line_then_a_rest_then_a_retry() {
        let f = Fake::default();
        *f.refuse.borrow_mut() = Some("not_found: AS-1 has no meter \"runtime\"".into());
        let mut m = meters(&f);
        let t = tiles_with("100", T0);
        let lines = tick(&mut m, &t, T0);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0, Level::Warn);
        assert!(lines[0].1.contains(ENTITY) && lines[0].1.contains("AS-1"));
        assert!(m.is_parked(ENTITY, T0 + MIN));
        let asked = *f.asked.borrow();
        // the whole rest, minute by minute: no more lines, no more asking,
        // nothing written
        let mut now = T0;
        while now < T0 + PARK_MS - MIN {
            now += MIN;
            t.heard(now);
            assert!(tick(&mut m, &t, now).is_empty());
        }
        assert_eq!(*f.asked.borrow(), asked);
        assert!(f.wrote.borrow().is_empty());
        // after the rest it tries again; the same refusal is not said twice
        now = T0 + PARK_MS;
        t.heard(now);
        assert!(tick(&mut m, &t, now).is_empty());
        assert!(f.wrote.borrow().is_empty());
        assert!(m.is_parked(ENTITY, now + MIN), "and rests again");
        // the person adds the meter: the next try writes
        *f.refuse.borrow_mut() = None;
        now += PARK_MS;
        t.heard(now);
        let lines = tick(&mut m, &t, now);
        assert_eq!(*f.wrote.borrow(), vec![100.0]);
        assert_eq!(lines[0].0, Level::Info);
        assert!(!m.is_parked(ENTITY, now));
    }

    #[test]
    fn no_log_line_carries_the_value() {
        let f = Fake::default();
        *f.last.borrow_mut() = Some(LedgerLast {
            value: 90_000.0,
            at_ms: T0 - 600 * MIN,
        });
        let mut m = meters(&f);
        let t = tiles_with("12345.678", T0);
        let mut all = tick(&mut m, &t, T0);
        set(&t, "98765.4321");
        t.heard(T0 + 61 * MIN);
        all.extend(tick(&mut m, &t, T0 + 61 * MIN));
        set(&t, "abc 98765.4321");
        t.heard(T0 + 62 * MIN);
        all.extend(tick(&mut m, &t, T0 + 62 * MIN));
        *f.refuse.borrow_mut() = Some("not_found: nothing".into());
        set(&t, "98766.4321");
        t.heard(T0 + 130 * MIN);
        all.extend(tick(&mut m, &t, T0 + 130 * MIN));
        // the went-down line, the reading, the not-a-number line, the refusal
        assert_eq!(all.len(), 4, "{all:?}");
        for (_, line) in &all {
            assert!(
                !line.contains("12345") && !line.contains("98765") && !line.contains("98766"),
                "{line}"
            );
        }
    }

    #[test]
    fn a_ledger_complaint_is_kept_short() {
        let p = flynnos_items::schema::Problem::new("/ops/0", "not_found", "x".repeat(2000));
        assert!(say(&[p]).chars().count() <= ERROR_MAX);
    }
}
