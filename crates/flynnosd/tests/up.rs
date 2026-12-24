//! "Up" end to end below the socket: the runner's step over a real kernel
//! (tickets and assets plugins, in-memory ledger), a scripted reachability
//! and a scripted plugin. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_devices::fake::{FakeDevice, FakeHealth};
use flynnos_devices::health::{Board, Monitor, Reach, State, UpConfig, parse_targets, resolve};
use flynnos_devices::{Hub, NoCredentials, parse_devices};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_platform::HomeZone;
use flynnos_tron::{Principal, Tron, TronConfig};
use flynnosd::up::{DeviceJudge, LedgerSink, Listed, close_reason, step, switched_off};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Scripted(Mutex<Result<u64, String>>);
impl Reach for Scripted {
    fn reach(&self, _: &str, _: u16, _: Duration) -> Result<u64, String> {
        self.0.lock().unwrap().clone()
    }
}

const CFG: &str = r#"
[up]
down_alert_s = 60
[[device]]
id = "ha"
plugin = "fake"
[device.native]
[[target]]
id = "ha-yellow"
device = "ha"
host = "ha.example"
port = 8123
important = true
stale_after_s = 600
"#;

struct Rig {
    tron: Arc<Tron<MemStore>>,
    clock: Arc<ManualClock>,
    monitor: Monitor,
    sink: LedgerSink<MemStore>,
    reach: Scripted,
    fake: Arc<FakeDevice>,
    hub: Hub,
    board: Board,
}

fn rig() -> Rig {
    let plugins = flynnos_mcp::default_plugins(&HomeZone::default()).unwrap();
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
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
    let fake = Arc::new(FakeDevice::new());
    let devices = parse_devices(CFG).unwrap();
    let hub = Hub::new(vec![fake.clone()], devices.clone(), Arc::new(NoCredentials)).unwrap();
    let (up, raw) = parse_targets(CFG).unwrap();
    let targets = resolve(&raw, &devices).unwrap();
    Rig {
        sink: LedgerSink::new(Arc::clone(&tron), "t1"),
        monitor: Monitor::new(up, targets, 0),
        tron,
        clock,
        reach: Scripted(Mutex::new(Ok(12))),
        fake,
        hub,
        board: Board::new(),
    }
}

impl Rig {
    fn step(&mut self, now: i64) {
        step(
            &mut self.monitor,
            Some(&self.hub),
            &self.reach,
            &mut self.sink,
            &self.board,
            now,
        );
    }
    fn state(&self) -> State {
        self.board
            .snapshot()
            .into_iter()
            .find(|s| s.id == "ha-yellow")
            .unwrap()
            .state
    }
    /// (kind, fields) of every live item of a kind
    fn items(&self, kind: &str) -> Vec<(u64, serde_json::Value, bool)> {
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == kind && !i.voided)
                .map(|i| {
                    (
                        i.id,
                        serde_json::Value::Object(i.fields.clone()),
                        i.closed.is_some(),
                    )
                })
                .collect()
        })
    }
}

#[test]
fn up_down_and_back_is_recorded_on_the_asset_and_asked_once() {
    let mut r = rig();
    let t = |s: i64| 1_000_000 + s * 1000;

    // first answer: Up, and the asset exists with its last seen
    r.step(t(0));
    assert_eq!(r.state(), State::Up);
    let assets = r.items("asset");
    assert_eq!(assets.len(), 1, "{assets:?}");
    assert_eq!(assets[0].1["import"]["external_id"], "ha-yellow");
    assert_eq!(assets[0].1["confirm"], "unconfirmed");

    // the device stops answering: one lost probe is looked at again
    *r.reach.0.lock().unwrap() = Err("timed out".into());
    r.step(t(30));
    assert_eq!(r.state(), State::Up);
    r.step(t(35));
    assert_eq!(r.state(), State::Down);
    let readings = r.items("reading");
    assert_eq!(readings.len(), 2, "unknown->up and up->down: {readings:?}");
    let texts: Vec<_> = readings
        .iter()
        .map(|x| x.1["value"].as_str().unwrap().to_owned())
        .collect();
    assert!(texts.contains(&"unknown -> up".to_string()), "{texts:?}");
    assert!(
        texts.contains(&"up -> down: timed out".to_string()),
        "{texts:?}"
    );
    // nothing asked yet
    assert!(r.items("question").is_empty());

    // more failed probes change nothing in the ledger
    r.step(t(65));
    assert_eq!(r.items("reading").len(), 2);

    // down for the alert time (60 s): one question in waiting on Flynn
    r.step(t(125));
    let q = r.items("question");
    assert_eq!(q.len(), 1, "{q:?}");
    let subject = q[0].1["subject"].as_str().unwrap();
    assert!(
        subject.starts_with("HA Yellow is Down: timed out"),
        "{subject}"
    );
    assert!(subject.ends_with("(up:ha-yellow)"));
    assert!(!q[0].2, "still open");
    r.step(t(35 + 400));
    assert_eq!(r.items("question").len(), 1, "asked once");

    // it comes back: the question is dropped, the change recorded
    *r.reach.0.lock().unwrap() = Ok(9);
    r.step(t(35 + 800));
    assert_eq!(r.state(), State::Up);
    let q = r.items("question");
    assert_eq!(q.len(), 1);
    assert!(q[0].2, "closed again: {q:?}");
    assert_eq!(r.items("reading").len(), 3);
    assert_eq!(r.items("asset").len(), 1);
}

/// FT-377 (R7): a restart with nothing really changed writes nothing to the
/// asset, so no session is told that the asset changed.
#[test]
fn a_restart_with_no_real_change_leaves_the_asset_untouched() {
    let mut r = rig();
    r.step(1_000_000);
    let before = r.tron.reader().read(|v, _| {
        let a = v.items.values().find(|i| i.kind == "asset").unwrap();
        (a.id, a.version, a.fields.clone())
    });
    // a day later the service restarts; the target still answers
    r.clock.advance(2 * 86_400_000);
    let (up, raw) = parse_targets(CFG).unwrap();
    let targets = resolve(&raw, &parse_devices(CFG).unwrap()).unwrap();
    r.monitor = Monitor::new(up, targets, 90_000_000);
    r.sink = LedgerSink::new(Arc::clone(&r.tron), "t2");
    r.step(90_000_000);
    r.step(90_000_000 + 70_000);
    let after = r.tron.reader().read(|v, _| {
        let a = v.items.values().find(|i| i.kind == "asset").unwrap();
        (a.id, a.version, a.fields.clone())
    });
    assert_eq!(before, after);
    assert_eq!(r.items("asset").len(), 1);
}

#[test]
fn a_restart_does_not_ask_twice_and_a_plugin_key_failure_shows() {
    let mut r = rig();
    r.fake.set_health(
        "ha",
        FakeHealth {
            auth: Some("token refused".into()),
            ..FakeHealth::default()
        },
    );
    r.step(1_000_000);
    assert_eq!(r.state(), State::KeyFailed);
    r.step(1_000_000 + 61_000);
    assert_eq!(r.items("question").len(), 1);

    // a new runner over the same ledger (the service restarted) while it is
    // still bad: it finds the open question and does not raise another
    let (up, raw) = parse_targets(CFG).unwrap();
    let targets = resolve(&raw, &parse_devices(CFG).unwrap()).unwrap();
    r.monitor = Monitor::new(UpConfig { ..up }, targets, 5_000_000);
    r.sink = LedgerSink::new(Arc::clone(&r.tron), "t2");
    r.step(5_000_000);
    r.step(5_000_000 + 70_000);
    assert_eq!(r.items("question").len(), 1);

    // fixing the key and a stale reading are both seen by the board
    r.fake.set_health(
        "ha",
        FakeHealth {
            age_ms: Some(700_000),
            updating: None,
            ..FakeHealth::default()
        },
    );
    r.step(5_000_000 + 200_000);
    assert_eq!(r.state(), State::Stale);
    let why = r.board.read("@health/ha-yellow", 0).unwrap();
    assert_eq!(why["why"], "last good reading 12m ago");
}

#[test]
fn an_updating_device_is_not_asked_about() {
    let mut r = rig();
    r.step(1_000_000);
    r.fake.set_health(
        "ha",
        FakeHealth {
            updating: Some("installing an update".into()),
            ..FakeHealth::default()
        },
    );
    *r.reach.0.lock().unwrap() = Err("timed out".into());
    r.step(1_030_000);
    r.step(1_030_000 + 600_000);
    assert_eq!(r.state(), State::Updating);
    assert!(r.items("question").is_empty());
}

#[test]
fn a_question_asked_before_a_restart_closes_when_it_is_up_after() {
    let mut r = rig();
    *r.reach.0.lock().unwrap() = Err("timed out".into());
    r.step(1_000_000);
    r.step(1_000_000 + 61_000);
    assert_eq!(r.items("question").len(), 1);

    // the service restarts and the target answers at once: the new monitor
    // never raised, so only the Up transition can close the old question
    let (up, raw) = parse_targets(CFG).unwrap();
    let targets = resolve(&raw, &parse_devices(CFG).unwrap()).unwrap();
    r.monitor = Monitor::new(up, targets, 5_000_000);
    r.sink = LedgerSink::new(Arc::clone(&r.tron), "t2");
    *r.reach.0.lock().unwrap() = Ok(7);
    r.step(5_000_000);
    assert_eq!(r.state(), State::Up);
    let q = r.items("question");
    assert_eq!(q.len(), 1);
    assert!(q[0].2, "closed after the restart: {q:?}");
}

#[test]
fn a_question_closed_by_an_update_says_updating_not_up_again() {
    let mut r = rig();
    r.step(1_000_000);
    *r.reach.0.lock().unwrap() = Err("timed out".into());
    r.step(1_030_000);
    r.step(1_035_000);
    r.step(1_035_000 + 61_000);
    assert_eq!(r.items("question").len(), 1);

    // an update starts: it is not Up, and it is not a problem either
    r.fake.set_health(
        "ha",
        FakeHealth {
            updating: Some("installing an update".into()),
            ..FakeHealth::default()
        },
    );
    *r.reach.0.lock().unwrap() = Ok(9);
    r.step(1_035_000 + 130_000);
    assert_eq!(r.state(), State::Updating);
    let q = r.items("question");
    assert!(q[0].2, "closed: {q:?}");
    // and the reason it is dropped for is not "Up again"
    assert_eq!(close_reason(State::Updating), "it is updating");
    assert_eq!(close_reason(State::Up), "it is Up again");
}

/// FT-1468: the question of an important target that is down must not be lost
/// because one write of it failed.
#[test]
fn a_question_that_could_not_be_written_is_asked_again() {
    let mut r = rig();
    // another write holds the key the sink uses first, so its first write fails
    let who = Principal::connector("up", "t1");
    let p = r
        .tron
        .plan(
            &who,
            &serde_json::json!([{"op": "import_asset", "source": "up", "external_id": "other",
                "fields": {"name": "Other box", "type": "computer"}}]),
            None,
        )
        .unwrap();
    r.tron.apply(&who, p.n, "up-t1-0").unwrap();

    // down from the start: no asset yet, so the question is the first write
    *r.reach.0.lock().unwrap() = Err("timed out".into());
    r.step(1_000_000);
    r.step(1_000_000 + 61_000);
    assert!(r.items("question").is_empty(), "the first write fails");
    r.step(1_000_000 + 200_000);
    assert_eq!(r.items("question").len(), 1);
}

/// FT-1470: a target pinned to an asset does not write a last-seen reading on
/// every check, and a restart does not write another one.
#[test]
fn a_pinned_asset_gets_one_last_seen_reading_a_day() {
    let mut r = rig();
    let who = Principal::cli("test", "t");
    let p = r
        .tron
        .plan(
            &who,
            &serde_json::json!([{"op": "create", "kind": "asset",
                "fields": {"name": "Pinned box", "type": "computer"}}]),
            None,
        )
        .unwrap();
    r.tron.apply(&who, p.n, "k-pin-1").unwrap();
    let asset = flynnos_items::ids::display(r.items("asset")[0].0);
    let cfg = format!("{CFG}asset = \"{asset}\"\n");
    let monitor = |now| {
        let (up, raw) = parse_targets(&cfg).unwrap();
        let targets = resolve(&raw, &parse_devices(&cfg).unwrap()).unwrap();
        Monitor::new(up, targets, now)
    };
    let last_seen = |r: &Rig| {
        r.items("reading")
            .iter()
            .filter(|x| x.1["meter"] == "last-seen")
            .count()
    };

    let start = 1_000_000;
    r.monitor = monitor(start);
    // a day of healthy checks, one every 15 minutes
    for k in 0..96 {
        r.step(start + k * 900_000);
    }
    assert_eq!(last_seen(&r), 1);
    // the service restarts within the day
    r.monitor = monitor(start + 86_000_000);
    r.sink = LedgerSink::new(Arc::clone(&r.tron), "t2");
    r.step(start + 86_000_000);
    assert_eq!(last_seen(&r), 1);
    // a day after the first one there is a second
    r.step(start + 87_000_000);
    assert_eq!(last_seen(&r), 2);
}

/// FT-1719: a reading made with a bad clock, dated in the future, must not
/// stay the one the next write is measured from.
#[test]
fn a_last_seen_dated_in_the_future_does_not_keep_writing() {
    let mut r = rig();
    let who = Principal::cli("test", "t");
    let p = r
        .tron
        .plan(
            &who,
            &serde_json::json!([{"op": "create", "kind": "asset",
                "fields": {"name": "Pinned box", "type": "computer"}}]),
            None,
        )
        .unwrap();
    r.tron.apply(&who, p.n, "k-pin-2").unwrap();
    let asset = flynnos_items::ids::display(r.items("asset")[0].0);
    let cfg = format!("{CFG}asset = \"{asset}\"\n");
    let monitor = |now| {
        let (up, raw) = parse_targets(&cfg).unwrap();
        let targets = resolve(&raw, &parse_devices(&cfg).unwrap()).unwrap();
        Monitor::new(up, targets, now)
    };
    let last_seen = |r: &Rig| {
        r.items("reading")
            .iter()
            .filter(|x| x.1["meter"] == "last-seen")
            .count()
    };
    // one check while the clock is thirty days ahead
    let start = 1_000_000_000;
    r.monitor = monitor(start + 2_592_000_000);
    r.step(start + 2_592_000_000);
    assert_eq!(last_seen(&r), 1);
    // the clock is right again: one new reading, then quiet for a day
    r.monitor = monitor(start);
    r.sink = LedgerSink::new(Arc::clone(&r.tron), "t2");
    for k in 0..8 {
        r.step(start + k * 900_000);
    }
    assert_eq!(last_seen(&r), 2);
}

struct Flip(Arc<std::sync::atomic::AtomicBool>);

impl flynnos_devices::reach::Carry for Flip {
    fn answers(&self, _: &str, _: u16) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn ssh(
        &self,
        _: &[String],
        _: &[u8],
        _: Duration,
    ) -> Result<flynnos_devices::reach::Raw, String> {
        Err("not used".into())
    }
}

/// FT-1798: an always-on device that goes silent is asked about once, the
/// question goes when it answers, and an unmarked one is never asked about.
#[test]
fn an_always_on_device_is_asked_about_once_and_cleared_when_it_answers() {
    let r = rig();
    let answers = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reach = flynnos_devices::reach::Reach::with_carry(
        std::path::Path::new("/nonexistent"),
        Arc::new(Flip(answers.clone())),
    );
    let machine = [flynnos_devices::reach::Machine {
        id: "DV-1".into(),
        name: "bench".into(),
        addresses: vec!["192.0.2.10".into()],
        port: 22,
        login: "claude".into(),
        host_keys: vec![],
    }];
    let marked = [("DV-1".to_string(), "bench".to_string())];
    let mut judge = DeviceJudge::default();
    let mut sink = LedgerSink::new(Arc::clone(&r.tron), "dv1");
    let t = |s: i64| 1_000_000 + s * 1000;
    let mut look = |s: i64, marked: &[(String, String)]| {
        reach.look(&machine, t(s));
        let mut listed = r.tron.reader().read(|v, _| Listed::read(v, &[]));
        listed.marked = marked.to_vec();
        judge.judge(&listed, &reach, &mut sink, &r.board, t(s));
    };

    // silent but not marked: nothing, however long
    for s in [0, 120, 240, 360] {
        look(s, &[]);
    }
    assert!(r.items("question").is_empty());
    assert!(
        r.board
            .devices()
            .iter()
            .all(|d| d.status.state != State::Down)
    );

    // marked: down, one question, also on the next round
    look(480, &marked);
    look(600, &marked);
    let q = r.items("question");
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(q[0].1["subject"], "bench is Down (up:DV-1)");
    assert_eq!(down(&r.board), 1);

    answers.store(true, std::sync::atomic::Ordering::SeqCst);
    look(720, &marked);
    assert!(r.items("question")[0].2, "closed");
    assert!(
        r.board
            .devices()
            .iter()
            .all(|d| d.status.state != State::Down)
    );
}

/// Put a ready device at `address` on the list, as Flynn's yes leaves it.
fn listed(r: &Rig, address: &str, always_on: bool) {
    let who = Principal::mcp("desk-a", "desk-a-conn");
    let ops = serde_json::json!([{"op": "create", "kind": "device",
        "fields": {"name": "bench", "addresses": [address], "always_on": always_on}}]);
    let p = r.tron.plan(&who, &ops, None).unwrap();
    r.tron.apply(&who, p.n, "k-dv-make").unwrap();
    let ops = r
        .tron
        .reader()
        .read(|v, _| flynnos_tron::device_accept::accept_ops(v, "DV-1", None).expect("an accept"));
    let yes = Principal::mcp_accept("desk-a", "s-accept");
    let p = r.tron.plan(&yes, &ops.1, None).unwrap();
    r.tron.apply(&yes, p.n, "k-dv-yes").unwrap();
}

fn down(board: &Board) -> usize {
    board
        .devices()
        .iter()
        .filter(|d| d.status.state == State::Down)
        .count()
}

/// The service with the device list judging: the ha-yellow target answered,
/// then goes silent for ten minutes while the devices are looked at every two.
struct Run {
    r: Rig,
    answers: Arc<std::sync::atomic::AtomicBool>,
    reach: Arc<flynnos_devices::reach::Reach>,
    judge: DeviceJudge,
    sink: LedgerSink<MemStore>,
}

impl Run {
    fn new(device: Option<(&str, bool)>) -> Run {
        let mut r = rig();
        if let Some((address, always_on)) = device {
            listed(&r, address, always_on);
        }
        let answers = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let reach = Arc::new(flynnos_devices::reach::Reach::with_carry(
            std::path::Path::new("/nonexistent"),
            Arc::new(Flip(answers.clone())),
        ));
        let (up, raw) = parse_targets(CFG).unwrap();
        let targets = resolve(&raw, &parse_devices(CFG).unwrap()).unwrap();
        r.monitor = Monitor::new(up, targets, 0)
            .with_silent_off(switched_off(Arc::clone(&r.tron), reach.clone()));
        let sink = LedgerSink::new(Arc::clone(&r.tron), "dv1");
        let mut run = Run {
            r,
            answers,
            reach,
            judge: DeviceJudge::default(),
            sink,
        };
        run.at(0);
        *run.r.reach.0.lock().unwrap() = Err("timed out".into());
        run
    }

    /// One moment, `s` seconds in: the target check, and every two minutes
    /// the device look.
    fn at(&mut self, s: i64) {
        let now = 1_000_000 + s * 1000;
        self.r.step(now);
        if s % 120 == 0 {
            let machines = self
                .r
                .tron
                .reader()
                .read(|v, _| flynnos_mcp::reach::ready_machines(v));
            self.reach.look(&machines, now);
            let listed = self.r.tron.reader().read(|v, _| Listed::read(v, &[]));
            self.judge
                .judge(&listed, &self.reach, &mut self.sink, &self.r.board, now);
        }
    }

    fn run(&mut self, from: i64, to: i64) {
        for s in (from..=to).step_by(5) {
            self.at(s);
        }
    }

    fn open(&self) -> Vec<String> {
        self.r
            .items("question")
            .into_iter()
            .filter(|q| !q.2)
            .map(|q| q.1["subject"].as_str().unwrap().to_owned())
            .collect()
    }

    fn set_answers(&self, on: bool) {
        self.answers.store(on, std::sync::atomic::Ordering::SeqCst);
    }
}

fn silent_for_ten_minutes(device: Option<(&str, bool)>) -> (State, Vec<String>, usize) {
    let mut run = Run::new(device);
    run.set_answers(false);
    run.run(30, 600);
    // every question ever raised was still open: none was asked and dropped
    assert_eq!(run.r.items("question").len(), run.open().len());
    (run.r.state(), run.open(), down(&run.r.board))
}

/// FT-1798: the device answers and only the target's port is silent: the
/// target alarms, and one later missed look neither drops nor repeats it.
#[test]
fn a_silent_port_on_a_device_that_answers_still_alarms() {
    let mut run = Run::new(Some(("ha.example", true)));
    run.run(30, 355);
    assert_eq!(run.r.state(), State::Down);
    let asked = run.open();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].ends_with("(up:ha-yellow)"), "{asked:?}");

    run.set_answers(false);
    run.run(360, 400);
    assert_eq!(run.r.state(), State::Down);
    assert_eq!(run.open(), asked);
    run.set_answers(true);
    run.run(405, 600);
    assert_eq!(run.open(), asked);
    assert_eq!(run.r.items("question").len(), 1);
}

/// FT-1798: only the login is silent while a watched address answers: the
/// machine is on. When that goes silent too, down after the usual wait.
#[test]
fn a_device_with_a_watched_address_answering_is_not_down() {
    let mut run = Run::new(Some(("ha.example", true)));
    *run.r.reach.0.lock().unwrap() = Ok(9);
    run.set_answers(false);
    run.run(30, 900);
    assert_eq!(run.r.state(), State::Up);
    assert_eq!(down(&run.r.board), 0);
    assert!(run.r.items("question").is_empty());
    assert_eq!(
        run.reach.verdict("DV-1", 1_900_000),
        flynnos_devices::reach::Verdict::LoginSilent
    );

    *run.r.reach.0.lock().unwrap() = Err("timed out".into());
    run.run(905, 1100);
    assert_eq!(down(&run.r.board), 0);
    run.run(1105, 1500);
    assert_eq!(down(&run.r.board), 1);
    assert_eq!(run.open(), ["bench is Down (up:DV-1)"]);
    assert_eq!(run.r.items("question").len(), 1);

    // the address answers again: not down at once, the question at the look
    *run.r.reach.0.lock().unwrap() = Ok(9);
    run.run(1505, 2040);
    assert_eq!(down(&run.r.board), 0);
    assert!(run.open().is_empty(), "{:?}", run.open());
}

/// FT-1798: after a restart the judge knows nothing, and still drops the
/// question of a device that is no longer marked.
#[test]
fn a_question_is_dropped_after_a_restart_when_the_mark_is_gone() {
    let mut run = Run::new(Some(("ha.example", true)));
    run.set_answers(false);
    run.run(30, 600);
    assert_eq!(run.open(), ["bench is Down (up:DV-1)"]);

    let who = Principal::mcp("desk-a", "desk-a-conn");
    let v = run.r.tron.reader().read(|v, _| {
        v.items
            .values()
            .find(|i| i.kind == "device")
            .unwrap()
            .version
    });
    let ops = serde_json::json!([{"op": "update", "id": "DV-1",
        "expected_version": format!("v:{v}"), "set": {"always_on": false}}]);
    let p = run.r.tron.plan(&who, &ops, None).unwrap();
    run.r.tron.apply(&who, p.n, "k-dv-unmark").unwrap();
    run.judge = DeviceJudge::default();
    run.at(720);
    assert!(run.open().is_empty(), "{:?}", run.open());
}

/// FT-1798: a silent target that no device record names alarms as before.
#[test]
fn a_silent_target_that_is_no_listed_device_still_alarms() {
    for device in [None, Some(("192.0.2.10", true))] {
        let (state, asked, _) = silent_for_ten_minutes(device);
        assert_eq!(state, State::Down);
        let ha: Vec<&String> = asked
            .iter()
            .filter(|a| a.ends_with("(up:ha-yellow)"))
            .collect();
        assert_eq!(ha.len(), 1, "{asked:?}");
    }
}

#[test]
fn a_silent_target_that_is_an_unmarked_device_is_off() {
    let (state, asked, down) = silent_for_ten_minutes(Some(("HA.example", false)));
    assert_eq!(state, State::Off);
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(down, 0);
}

#[test]
fn a_silent_target_that_is_an_always_on_device_is_asked_about_once() {
    let (state, asked, down) = silent_for_ten_minutes(Some(("ha.example", true)));
    assert_eq!(state, State::Off);
    assert_eq!(asked, ["bench is Down (up:DV-1)"]);
    // counted once: the target is Off (Home leaves it out), the device is down
    assert_eq!(down, 1);
}
