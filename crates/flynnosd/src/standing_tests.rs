//! The standing checks over an in-memory store and a made-up PERISCOPE state.
//! Every value is synthetic.

use super::*;
use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::store::CounterRng;
use flynnos_tron::TronConfig;

const REPO: &str = "example/app";

struct T {
    tron: Arc<Tron<MemStore>>,
    dir: PathBuf,
    keys: std::cell::Cell<u32>,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn noon() -> i64 {
    days_from_civil(2026, 12, 5) * DAY_MS + 12 * 3_600_000
}

fn boot(name: &str) -> T {
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_tickets::default_plugins(flynnos_tickets::computed::utc_day()).unwrap(),
        TronConfig {
            owner_verifier: None,
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(noon())),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("flynnos-standing-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    T {
        tron: Arc::new(tron),
        dir,
        keys: std::cell::Cell::new(0),
    }
}

impl T {
    fn task(&self) -> Task<MemStore> {
        Task::new(
            Arc::clone(&self.tron),
            self.dir.join("state.json"),
            "standing-test".into(),
        )
    }

    fn saw(&self, tracks: Value, open: Value, main_runs: Value) {
        let mut repo = json!({"open_prs": open});
        if !main_runs.is_null() {
            repo["main_runs"] = main_runs;
        }
        let state = json!({"periscope": 2,
            "repos": [{"repo": REPO, "team": "t", "main": "main"}],
            "state": {REPO: repo}, "tracks": tracks});
        std::fs::write(self.dir.join("state.json"), state.to_string()).unwrap();
    }

    fn create(&self, lines: Value) -> String {
        let who = Principal::mcp("desk-a", "desk-a-s1");
        let ops = json!([{"op":"create","kind":"build",
            "fields":{"subject":"Ship the pump page","acceptance":lines}}]);
        let p = self.tron.plan(&who, &ops, None).unwrap();
        self.keys.set(self.keys.get() + 1);
        let key = format!("k-desk-{:06}", self.keys.get());
        match self.tron.apply(&who, p.n, &key) {
            Ok(Done::Applied(a)) => display(a.committed.created[0].0),
            other => panic!("{other:?}"),
        }
    }

    fn lines(&self, id: &str) -> Vec<Value> {
        self.tron.reader().read(|v, _| {
            let it = v.items.values().find(|i| display(i.id) == id).unwrap();
            it.fields["acceptance"].as_array().unwrap().clone()
        })
    }
}

fn line(check: &str) -> Value {
    json!({"text": format!("check {check}"), "done": false, "check": check})
}

fn track(ticket: &str, pr: u64, live: Option<i64>) -> Value {
    json!({"ticket": ticket, "repo": REPO, "pr": pr, "sha": "0123456789abcdef0123456789abcdef01234567",
        "merged": noon() - 1000, "live": live})
}

#[test]
fn only_the_fixed_checks_are_known() {
    assert_eq!(Check::parse("merged"), Some(Check::Merged));
    assert_eq!(Check::parse("live"), Some(Check::Live));
    assert_eq!(Check::parse("ci_green:5"), Some(Check::CiGreen(5)));
    for other in [
        "ci_green:0",
        "kora_quiet:disk_full:7",
        "rm -rf /",
        "sh:true",
    ] {
        assert_eq!(Check::parse(other), None, "{other}");
    }
}

#[test]
fn a_merge_is_seen_and_live_waits_for_the_deploy() {
    let t = boot("merged");
    let id = t.create(json!([line("merged"), line("live"), {"text":"by hand","done":false}]));
    let mut task = t.task();
    assert_eq!(task.pass(), 0, "no state file yet");

    t.saw(json!([track(&id, 12, None)]), json!([]), Value::Null);
    assert_eq!(task.pass(), 1);
    let l = t.lines(&id);
    assert_eq!(
        (&l[0]["done"], &l[0]["how"], &l[0]["ref"]),
        (&json!(true), &json!("seen"), &json!("example/app#12"))
    );
    assert_eq!(l[1]["done"], json!(false));
    assert_eq!(l[2], json!({"text":"by hand","done":false}));
    assert_eq!(task.pass(), 0, "a settled line is not written again");

    t.saw(
        json!([track(&id, 12, Some(noon()))]),
        json!([]),
        Value::Null,
    );
    assert_eq!(task.pass(), 1);
    assert_eq!(t.lines(&id)[1]["how"], json!("seen"));
}

#[test]
fn an_open_pull_request_or_another_pr_holds_a_line_back() {
    let t = boot("open");
    let id = t.create(json!([line("merged")]));
    let other = t.create(json!([
        {"text":"the second half","done":false,"check":"merged","ref":"PR#13"}
    ]));
    t.saw(
        json!([track(&id, 12, None), track(&other, 12, None)]),
        json!([{"pr": 14, "refs": [id], "trusted": true}]),
        Value::Null,
    );
    assert_eq!(t.task().pass(), 0);
}

#[test]
fn ci_green_needs_enough_runs_after_the_line_was_written() {
    let t = boot("ci");
    let id = t.create(json!([line("ci_green:2")]));
    let run = |at: i64, c: &str| json!({"workflow":"ci","conclusion":c,"created":at});
    let mut task = t.task();
    // one run since the line, the other before it
    t.saw(
        json!([]),
        json!([]),
        json!([run(noon() + 10, "success"), run(noon() - 10, "success")]),
    );
    assert_eq!(task.pass(), 0);
    t.saw(
        json!([]),
        json!([]),
        json!([run(noon() + 20, "failure"), run(noon() + 10, "success")]),
    );
    assert_eq!(task.pass(), 0);
    t.saw(
        json!([]),
        json!([]),
        json!([run(noon() + 30, "pending"), run(noon() + 20, "success")]),
    );
    assert_eq!(task.pass(), 0, "an unfinished run is not green");
    t.saw(
        json!([]),
        json!([]),
        json!([run(noon() + 30, "success"), run(noon() + 20, "success")]),
    );
    assert_eq!(task.pass(), 1);
    assert_eq!(t.lines(&id)[0]["how"], json!("ran"));
}

#[test]
fn regression_1913_an_untick_wins_until_something_new_happens() {
    let t = boot("untick");
    let id = t.create(json!([line("merged")]));
    let mut task = t.task();
    t.saw(json!([track(&id, 12, None)]), json!([]), Value::Null);
    assert_eq!(task.pass(), 1);

    let flynn = Principal::web_human("flynn", "portal:s-1");
    let version = t.tron.reader().read(|v, _| {
        let it = v.items.values().find(|i| display(i.id) == id).unwrap();
        it.version
    });
    let ops = json!([{"op":"update","id":id,"expected_version":format!("v:{version}"),
        "set":{"acceptance":[line("merged")]}}]);
    let p = t.tron.plan(&flynn, &ops, None).unwrap();
    assert!(matches!(
        t.tron.apply(&flynn, p.n, "k-flynn-000001"),
        Ok(Done::Applied(_))
    ));
    assert_eq!(task.pass(), 0, "the same merge does not tick it again");

    let mut newer = track(&id, 13, None);
    newer["merged"] = json!(noon() + 10);
    t.saw(json!([track(&id, 12, None), newer]), json!([]), Value::Null);
    assert_eq!(task.pass(), 1);
    assert_eq!(t.lines(&id)[0]["ref"], json!("example/app#13"));
}
