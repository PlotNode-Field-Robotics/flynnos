//! "Hours nobody typed": Home Assistant run-time counters as maintenance
//! readings, end to end below the daemon's thread. The real meters run over a
//! real kernel (tickets and assets plugins, in-memory ledger) and a real
//! `Tiles` store fed the way the reader feeds it, with a clock the test moves.
//! The last test hands what was written to the recurrence engine. Synthetic
//! data only.

use disc_store_file::MemStore;
use flynnos_assets::computed;
use flynnos_ha_read::{HaRead, Level, Link, Tiles};
use flynnos_items::model::{ItemState, JournalRec};
use flynnos_items::store::{Committed, CounterRng, ManualClock};
use flynnos_platform::HomeZone;
use flynnos_recur::{Baseline, MeterTrigger, Series, State, Status, Trigger, TriggerKind};
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use flynnosd::ha_meters::{Meters, PARK_MS, TronLedger};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::Arc;

/// 2026-12-05T12:00:00Z.
const T0: i64 = 1_796_472_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
const ENTITY: &str = "sensor.example_runtime";

fn run(tron: &Tron<MemStore>, who: &Principal, key: &str, ops: Value) -> Committed {
    let p = tron
        .plan(who, &ops, None)
        .unwrap_or_else(|r| panic!("{ops} refused: {:?}", r.problems));
    match tron.apply(who, p.n, key) {
        Ok(Done::Applied(a)) => a.committed,
        other => panic!("{ops}: {other:?}"),
    }
}

struct Rig {
    tron: Arc<Tron<MemStore>>,
    clock: Arc<ManualClock>,
    cfg: HaRead,
    tiles: Tiles,
    meters: Meters<TronLedger<MemStore>>,
    /// The test's own clock, in step with the ledger's.
    now: i64,
    lines: Vec<(Level, String)>,
    keys: u32,
}

impl Rig {
    /// Pump A (AS-1) with a counter `runtime` in hours, and the meters
    /// configured for it.
    fn new() -> Rig {
        Rig::with("AS-1", "runtime", "h")
    }

    /// The same ledger, the meters configured for `asset`, `meter` and `unit`.
    fn with(asset: &str, meter: &str, unit: &str) -> Rig {
        Rig::configured(asset, meter, unit, "")
    }

    /// The same, with more keys in the `[[ha_read.meter]]` block, one per
    /// line (`scale = 0.5\n`).
    fn configured(asset: &str, meter: &str, unit: &str, extra: &str) -> Rig {
        let plugins = flynnos_mcp::default_plugins(&HomeZone::default()).unwrap();
        let clock = Arc::new(ManualClock::new(T0));
        let tron = Arc::new(
            Tron::boot(
                MemStore::new(),
                plugins,
                TronConfig::default(),
                clock.clone(),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let setup = Principal::mcp("setup", "s0");
        let c = run(
            &tron,
            &setup,
            "setup-1",
            json!([{"op": "create", "kind": "asset",
                "fields": {"name": "Pump A", "type": "appliance"}}]),
        );
        assert_eq!(flynnos_items::ids::display(c.created[0].0), "AS-1");
        run(
            &tron,
            &setup,
            "setup-2",
            json!([{"op": "add_meter", "id": "AS-1", "name": "runtime", "unit": "h",
                "kind": "counter", "reason": "the pump's hour counter"}]),
        );
        let cfg = flynnos_ha_read::config::parse(
            format!(
                "enabled = true\nhost = \"ha.example\"\nport = 80\ntoken_file = \"/etc/t\"\n\
                 [[meter]]\nentity = \"{ENTITY}\"\nasset = \"{asset}\"\nmeter = \"{meter}\"\n\
                 unit = \"{unit}\"\n{extra}"
            )
            .parse::<toml::Table>()
            .unwrap(),
        )
        .unwrap();
        let tiles = Tiles::new(&cfg);
        let meters = Rig::meters_for(&tron, &cfg, T0);
        Rig {
            tron,
            clock,
            cfg,
            tiles,
            meters,
            now: T0,
            lines: Vec::new(),
            keys: 0,
        }
    }

    fn meters_for(
        tron: &Arc<Tron<MemStore>>,
        cfg: &HaRead,
        now: i64,
    ) -> Meters<TronLedger<MemStore>> {
        let ledger = TronLedger::new(
            Arc::clone(tron),
            &format!("ha-meters-{now}"),
            HomeZone::default(),
        );
        Meters::new(&cfg.meters, ledger)
    }

    /// The service restarts: nothing is remembered but the ledger.
    fn restart(&mut self) {
        self.tiles = Tiles::new(&self.cfg);
        self.meters = Rig::meters_for(&self.tron, &self.cfg, self.now);
    }

    fn at(&mut self, ms: i64) {
        assert!(ms >= self.now, "the clock only goes forward");
        self.clock.advance(ms - self.now);
        self.now = ms;
    }

    /// Home Assistant says `state` now, on a live link.
    fn feed(&self, state: &str) {
        self.tiles.set_link(Link::Up);
        self.tiles.heard(self.now);
        self.tiles.apply_event(&json!({"a": {ENTITY: {
            "s": state, "a": {}, "lu": self.now as f64 / 1000.0}}}));
    }

    /// One look at the entity; the readings written.
    fn tick(&mut self) -> usize {
        let lines = RefCell::new(Vec::new());
        let n = self.meters.tick(&self.tiles, self.now, &|l, s| {
            lines.borrow_mut().push((l, s.to_owned()))
        });
        self.lines.extend(lines.into_inner());
        n
    }

    fn warns(&self) -> usize {
        self.lines.iter().filter(|(l, _)| *l == Level::Warn).count()
    }

    fn readings(&self) -> Vec<ItemState> {
        self.tron
            .reader()
            .read(|v, _| computed::readings(v).cloned().collect())
    }

    fn items(&self) -> usize {
        self.tron.reader().read(|v, _| v.items.len())
    }

    fn item(&self, id: &str) -> ItemState {
        let n = computed::ref_id(id, "AS").unwrap();
        self.tron
            .reader()
            .read(|v, _| v.items.get(&n).cloned())
            .unwrap()
    }

    fn journal(&self, rc: u64) -> JournalRec {
        self.tron
            .reader()
            .read(|v, _| v.journal.get(&rc).cloned())
            .unwrap()
    }

    /// A person's (or an agent's) reading through the app, as it would be.
    fn manual(&mut self, value: i64) {
        self.keys += 1;
        let who = Principal::human("flynn", "app-1");
        let ops = json!([{"op": "record_meter", "asset": "AS-1", "meter": "runtime",
            "value": value}]);
        match self
            .tron
            .apply_inline(&who, &ops, &format!("manual-{}", self.keys))
        {
            Ok(Done::Applied(_)) => {}
            other => panic!("{other:?}"),
        }
    }
}

fn values(rs: &[ItemState]) -> Vec<f64> {
    rs.iter()
        .map(|r| r.fields["value"].as_f64().unwrap())
        .collect()
}

#[test]
fn a_meter_with_no_reading_gets_its_first_one_from_home_assistant() {
    let mut r = Rig::new();
    let asset_version = r.item("AS-1").version;
    r.feed("100");
    assert_eq!(r.tick(), 1);
    let rs = r.readings();
    assert_eq!(rs.len(), 1);
    let f = &rs[0].fields;
    assert_eq!(f["asset"], "AS-1");
    assert_eq!(f["meter"], "runtime");
    assert_eq!(f["value"], json!(100));
    assert_eq!(f["unit"], "h");
    // where it came from, in the ledger's own vocabulary, and no made-up time
    assert_eq!(f["source"], json!({"type": "ha", "ref": ENTITY}));
    assert!(f["note"].as_str().unwrap().contains(ENTITY));
    assert!(!f.contains_key("at") && !f.contains_key("confidence"));
    assert_eq!(rs[0].created.t, T0);
    // written by the connector, which the ledger labels outside data
    assert_eq!(rs[0].created.agent, "ha");
    let j = r.journal(rs[0].created.rc);
    assert_eq!(j.blob.at("role"), "connector");
    assert_eq!(j.blob.at("channel"), "connector");
    // one change per reading, and the asset itself was not touched
    assert_eq!(j.touched.len(), 1);
    assert_eq!(r.item("AS-1").version, asset_version);
    // one line in the log, with no number in it
    assert_eq!(r.lines.len(), 1);
    assert_eq!(r.lines[0].0, Level::Info);
    assert!(!r.lines[0].1.contains("100"), "{}", r.lines[0].1);
}

#[test]
fn a_decimal_reading_keeps_its_decimals() {
    let mut r = Rig::new();
    r.feed("104.5");
    assert_eq!(r.tick(), 1);
    assert_eq!(values(&r.readings()), vec![104.5]);
}

#[test]
fn scale_turns_the_counter_into_the_meters_unit() {
    // Home Assistant counts seconds; the meter is in hours
    let mut r = Rig::configured("AS-1", "runtime", "h", "scale = 0.000277778\n");
    r.feed("360000");
    assert_eq!(r.tick(), 1);
    r.at(T0 + 2 * HOUR);
    r.feed("367200");
    assert_eq!(r.tick(), 1);
    let got = values(&r.readings());
    // 360000 s and 367200 s, times the scale, kept to six decimals
    for (g, want) in got.iter().zip([100.00008, 102.000082]) {
        assert!((g - want).abs() < 1e-9, "{got:?}");
    }
    assert_eq!(got.len(), 2);
    // the number Home Assistant sent is nowhere in the ledger
    assert!(got.iter().all(|v| *v < 1000.0), "{got:?}");
}

#[test]
fn a_restart_does_not_write_the_same_reading_twice() {
    let mut r = Rig::new();
    r.feed("100");
    assert_eq!(r.tick(), 1);
    // restarted two minutes later: Home Assistant re-sends the same value
    r.at(T0 + 2 * MIN);
    r.restart();
    r.feed("100");
    for i in 0..5 {
        r.at(T0 + (2 + 70 * i) * MIN);
        r.feed("100");
        assert_eq!(r.tick(), 0, "round {i}");
    }
    assert_eq!(r.readings().len(), 1);
    // restarted again with the counter well ahead: the first sample only
    // seeds, the next one is the reading, once
    r.at(r.now + 3 * HOUR);
    r.restart();
    r.feed("107");
    assert_eq!(r.tick(), 0);
    r.at(r.now + MIN);
    r.feed("107");
    assert_eq!(r.tick(), 1);
    assert_eq!(r.tick(), 0, "the same instant again");
    r.at(r.now + 2 * HOUR);
    r.feed("107");
    assert_eq!(r.tick(), 0);
    assert_eq!(values(&r.readings()), vec![100.0, 107.0]);
}

#[test]
fn a_fast_second_sample_is_not_a_reading() {
    let mut r = Rig::new();
    r.feed("100");
    assert_eq!(r.tick(), 1);
    for (mins, want) in [(10, 0), (59, 0), (60, 1)] {
        r.at(T0 + mins * MIN);
        r.feed("130");
        assert_eq!(r.tick(), want, "{mins} minutes in");
    }
    assert_eq!(values(&r.readings()), vec![100.0, 130.0]);
}

#[test]
fn a_rise_below_the_step_is_not_a_reading() {
    let mut r = Rig::new();
    r.feed("100");
    assert_eq!(r.tick(), 1);
    r.at(T0 + 2 * HOUR);
    r.feed("100.9");
    assert_eq!(r.tick(), 0);
    r.at(T0 + 3 * HOUR);
    r.feed("101");
    assert_eq!(r.tick(), 1);
    assert_eq!(values(&r.readings()), vec![100.0, 101.0]);
}

#[test]
fn a_stale_link_writes_nothing_and_a_fresh_one_does() {
    let mut r = Rig::new();
    r.feed("100");
    // five minutes of silence: the link is stale, the number is old
    r.at(T0 + 5 * MIN);
    assert_eq!(r.tick(), 0);
    // the link is down or still connecting
    for link in [Link::Down, Link::Connecting] {
        r.tiles.set_link(link);
        r.tiles.heard(r.now);
        assert_eq!(r.tick(), 0, "{link:?}");
    }
    assert!(r.readings().is_empty());
    assert!(r.lines.is_empty(), "weather, not news: {:?}", r.lines);
    // the link is back and the value is heard again
    r.feed("100");
    assert_eq!(r.tick(), 1);
}

#[test]
fn unavailable_and_unknown_are_nothing_and_say_nothing() {
    let mut r = Rig::new();
    for (i, s) in ["unavailable", "unknown", " unavailable "]
        .iter()
        .enumerate()
    {
        r.at(T0 + i as i64 * MIN);
        r.feed(s);
        assert_eq!(r.tick(), 0, "{s}");
    }
    assert!(r.readings().is_empty());
    assert!(r.lines.is_empty(), "{:?}", r.lines);
}

#[test]
fn a_state_that_is_not_a_number_is_one_log_line() {
    let mut r = Rig::new();
    for (i, s) in ["on", "abc", "", "12 h", "NaN", "inf", "-5"]
        .iter()
        .enumerate()
    {
        r.at(T0 + i as i64 * MIN);
        r.feed(s);
        assert_eq!(r.tick(), 0, "{s:?}");
    }
    assert!(r.readings().is_empty());
    // not-a-number is said once; the negative one is a different thing
    assert_eq!(r.warns(), 2, "{:?}", r.lines);
}

#[test]
fn a_counter_that_went_down_is_not_recorded_and_is_said_once() {
    let mut r = Rig::new();
    r.manual(500);
    let person = r.readings();
    assert_eq!(person.len(), 1);
    // the sensor was replaced: its counter starts again from a few hours
    r.at(T0 + 3 * HOUR);
    for i in 0..40 {
        r.at(T0 + 3 * HOUR + i * MIN);
        r.feed(&format!("{}", 3 + i / 20));
        assert_eq!(r.tick(), 0, "minute {i}");
    }
    // nothing added, and the person's reading is as it was
    let now = r.readings();
    assert_eq!(now, person);
    assert_eq!(r.warns(), 1, "{:?}", r.lines);
    assert!(r.lines[0].1.contains("went down"), "{}", r.lines[0].1);
}

#[test]
fn a_persons_reading_is_the_one_home_assistant_builds_on() {
    let mut r = Rig::new();
    r.manual(500);
    let person = r.readings();
    r.at(T0 + 3 * HOUR);
    r.feed("510");
    assert_eq!(r.tick(), 0, "the first sample after a start only seeds");
    r.at(T0 + 3 * HOUR + MIN);
    r.feed("512");
    assert_eq!(r.tick(), 1);
    let rs = r.readings();
    assert_eq!(values(&rs), vec![500.0, 512.0]);
    // the person's reading is untouched: same item, same version, still manual
    assert_eq!(rs[0], person[0]);
    assert_eq!(rs[0].fields["source"], json!({"type": "manual"}));
    assert_eq!(rs[1].fields["source"]["type"], "ha");
}

#[test]
fn an_asset_that_is_not_there_is_one_log_line_and_no_writes() {
    let mut r = Rig::with("AS-9", "runtime", "h");
    let items = r.items();
    for i in 0..=180 {
        r.at(T0 + i * MIN);
        r.feed(&format!("{}", 100 + i));
        assert_eq!(r.tick(), 0, "minute {i}");
    }
    assert_eq!(r.items(), items, "nothing at all was written");
    assert_eq!(r.lines.len(), 1, "{:?}", r.lines);
    let (level, line) = &r.lines[0];
    assert_eq!(*level, Level::Warn);
    assert!(line.contains(ENTITY) && line.contains("AS-9"), "{line}");
    assert!(
        !line.contains("100") && !line.contains("280"),
        "no value in the log: {line}"
    );
}

#[test]
fn a_meter_that_is_not_there_waits_and_writes_once_it_is() {
    let mut r = Rig::with("AS-1", "pressure", "h");
    let items = r.items();
    for i in 0..=120 {
        r.at(T0 + i * MIN);
        r.feed("100");
        assert_eq!(r.tick(), 0, "minute {i}");
    }
    assert_eq!(r.items(), items);
    assert_eq!(r.lines.len(), 1, "{:?}", r.lines);
    // a person adds the meter; no restart is needed
    r.at(T0 + 3 * HOUR);
    let owner = Principal::mcp("setup", "s0");
    run(
        &r.tron,
        &owner,
        "setup-3",
        json!([{"op": "add_meter", "id": "AS-1", "name": "pressure", "unit": "h",
            "kind": "counter", "reason": "now it exists"}]),
    );
    // still resting
    r.at(T0 + PARK_MS - MIN);
    r.feed("100");
    assert_eq!(r.tick(), 0);
    r.at(T0 + PARK_MS + MIN);
    r.feed("100");
    assert_eq!(r.tick(), 1);
    assert_eq!(r.readings().len(), 1);
    assert_eq!(r.readings()[0].fields["meter"], "pressure");
}

#[test]
fn a_unit_that_does_not_fit_the_meter_is_refused_once() {
    let mut r = Rig::with("AS-1", "runtime", "mi");
    let items = r.items();
    for i in 0..30 {
        r.at(T0 + i * MIN);
        r.feed("100");
        assert_eq!(r.tick(), 0);
    }
    assert_eq!(r.items(), items);
    assert_eq!(r.warns(), 1, "{:?}", r.lines);
}

#[test]
fn a_correction_by_a_person_is_what_home_assistant_is_compared_to() {
    let mut r = Rig::new();
    r.feed("100");
    assert_eq!(r.tick(), 1);
    // a person finds that reading wrong and corrects it to 90 (a new reading
    // that names the old one, with a reason)
    r.at(T0 + HOUR);
    let first = flynnos_items::ids::display(r.readings()[0].id);
    let who = Principal::human("flynn", "app-1");
    let ops = json!([{"op": "record_meter", "asset": "AS-1", "meter": "runtime",
        "value": 90, "corrects": first, "reason": "typo"}]);
    match r.tron.apply_inline(&who, &ops, "fix-1") {
        Ok(Done::Applied(_)) => {}
        other => panic!("{other:?}"),
    }
    // the service restarts; Home Assistant says 95, which is above the
    // correction (90) though below the reading it replaced (100)
    r.at(T0 + 3 * HOUR);
    r.restart();
    r.feed("95");
    assert_eq!(r.tick(), 0, "the first sample after a start only seeds");
    r.at(T0 + 3 * HOUR + 2 * MIN);
    r.feed("96");
    assert_eq!(r.tick(), 1);
    assert_eq!(r.warns(), 0, "{:?}", r.lines);
    // the original and the correction are both still there, and the new one
    // is the third
    assert_eq!(values(&r.readings()), vec![100.0, 90.0, 96.0]);
}

/// The readings of the meter as the recurrence engine takes them.
fn recur_readings(r: &Rig) -> Vec<flynnos_recur::Reading> {
    let off = computed::utc();
    r.tron.reader().read(|v, _| {
        computed::readings(v)
            .filter(|x| computed::text(x, "meter") == Some("runtime"))
            .map(|x| flynnos_recur::Reading {
                asset: computed::text(x, "asset").map(str::to_owned),
                meter: "runtime".into(),
                at: computed::when_text(computed::reading_at(x, &off))
                    .parse()
                    .unwrap(),
                value: x.fields["value"].as_f64().unwrap(),
                reset: false,
            })
            .collect()
    })
}

/// What the planner says is next for "service the pump every 100 hours" with
/// the readings in the ledger: (when in ms, estimated, kind, status).
fn next_due(r: &Rig, now: i64) -> (i64, bool, TriggerKind, Status) {
    let series = Series::new(
        vec![Trigger::Meter(MeterTrigger {
            asset: Some("AS-1".into()),
            meter: "runtime".into(),
            every: 100.0,
            dip_tolerance: 0.5,
            rate_window_days: 0,
        })],
        computed::when_text(T0).parse().unwrap(),
        "UTC",
    );
    let state = State {
        last_completed: Some(computed::when_text(T0).parse().unwrap()),
        closed_count: 1,
        baselines: vec![Baseline {
            asset: Some("AS-1".into()),
            meter: "runtime".into(),
            value: 100.0,
        }],
        readings: recur_readings(r),
        ..State::default()
    };
    let plan = flynnos_recur::plan_next(&series, &state, computed::when_text(now).parse().unwrap())
        .unwrap();
    let next = plan.next.unwrap();
    let due = next.due.unwrap();
    (
        due.at.as_millisecond(),
        due.estimated,
        due.kind,
        next.status,
    )
}

#[test]
fn the_readings_move_the_estimate_and_reach_the_due_date() {
    let mut r = Rig::new();
    // day 0: the pump's counter reads 100 h, the same as when it was serviced
    r.feed("100");
    assert_eq!(r.tick(), 1);
    // light use: 2 h a day, one reading a day
    for d in 1..=5 {
        r.at(T0 + d * DAY);
        r.feed(&format!("{}", 100 + 2 * d));
        assert_eq!(r.tick(), 1, "day {d}");
    }
    let (light, estimated, kind, status) = next_due(&r, T0 + 5 * DAY);
    assert!(estimated, "a rate is a guess, never a hard date");
    assert_eq!(kind, TriggerKind::Meter);
    assert_ne!(status, Status::Overdue);
    // 90 hours to go at 2 h a day: about forty days away
    assert!(light > T0 + 30 * DAY, "{}", (light - T0) / DAY);
    // heavy use: 20 h a day for three days
    for d in 6..=8 {
        r.at(T0 + d * DAY);
        r.feed(&format!("{}", 110 + 20 * (d - 5)));
        assert_eq!(r.tick(), 1, "day {d}");
    }
    let (heavy, estimated, _, status) = next_due(&r, T0 + 8 * DAY);
    assert!(estimated);
    assert_ne!(status, Status::Overdue);
    assert!(heavy < light, "the date moved earlier: {heavy} vs {light}");
    assert!(heavy > T0 + 8 * DAY, "and it is still ahead");
    assert!(heavy < T0 + 15 * DAY, "{}", (heavy - T0) / DAY);
    // the counter passes the target: a hard date, at the reading, overdue
    r.at(T0 + 9 * DAY);
    r.feed("190");
    assert_eq!(r.tick(), 1);
    r.at(T0 + 10 * DAY);
    r.feed("210");
    assert_eq!(r.tick(), 1);
    let (due, estimated, kind, status) = next_due(&r, T0 + 10 * DAY + HOUR);
    assert!(!estimated);
    assert_eq!(kind, TriggerKind::Meter);
    assert_eq!(due, T0 + 10 * DAY);
    assert_eq!(status, Status::Overdue);
    // every reading it used was written by Home Assistant's feed, none typed
    assert!(
        r.readings()
            .iter()
            .all(|x| x.fields["source"]["type"] == "ha")
    );
}
