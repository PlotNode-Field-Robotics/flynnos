//! Standing checks (A6): an acceptance line may name a check FlynnOS runs
//! itself. When it holds, FlynnOS ticks the line and says how it knows:
//! `seen` for a watcher's sight (`merged`, `live`), `ran` for a CI result
//! (`ci_green:<n>`).
//!
//! The set of checks is fixed here ([`Check`]). Each reads only PERISCOPE's
//! saved state (`[sextant].periscope_state`): nothing from a ticket is ever
//! run, no network is opened and no device is touched. Any other check name,
//! `kora_quiet` included, is left alone.
//!
//! One thread, one pass at a time, a capped number of writes per pass. It
//! only ever ticks: a check that does not hold writes nothing and unticks
//! nothing. A closed ticket takes no update, so only open ones are looked at.
//! A claimed ticket is refused by the claim gate and tried again later.

use crate::logging;
use flynnos_items::ids::display;
use flynnos_items::model::{Event, ItemState, View};
use flynnos_mcp::brief::read_periscope_state;
use flynnos_periscope::{Periscope, Track, valid_repo};
use flynnos_platform::Shutdown;
use flynnos_tickets::computed::{DAY_MS, days_from_civil};
use flynnos_tickets::{kinds, standing};
use flynnos_tron::{ApplyErr, Done, Principal, Tron};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The agent these writes are recorded as, with role `connector`: the role,
/// not the name, is what makes `ran` and `seen` count.
const AGENT: &str = "standing";
/// Between passes.
const TICK: Duration = Duration::from_secs(300);
/// The most tickets written in one pass.
const MAX_WRITES: usize = 20;

/// A check a line may name. Nothing else is ever run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Merged,
    Live,
    CiGreen(usize),
}

impl Check {
    fn parse(s: &str) -> Option<Check> {
        match s {
            "merged" => Some(Check::Merged),
            "live" => Some(Check::Live),
            _ => s
                .strip_prefix("ci_green:")?
                .parse()
                .ok()
                .filter(|n| (1..=999).contains(n))
                .map(Check::CiGreen),
        }
    }

    fn how(self) -> &'static str {
        match self {
            Check::Merged | Check::Live => "seen",
            Check::CiGreen(_) => "ran",
        }
    }
}

/// One line waiting on a check.
struct Line {
    /// Its place in `acceptance`, from 0.
    at: usize,
    check: Check,
    reff: Option<String>,
    /// Only what happened after this counts (ms).
    since: i64,
}

struct Candidate {
    id: u64,
    version: u32,
    acceptance: Vec<Value>,
    lines: Vec<Line>,
}

/// What PERISCOPE saved.
struct Seen {
    raw: Value,
    p: Periscope,
}

/// `#12`, `PR#12`, `name#12` or `owner/name#12`: the repository named (if
/// any) and the number. Any other `ref` is prose and selects nothing.
fn pr_ref(s: &str) -> Option<(Option<&str>, u64)> {
    let (head, n) = s.trim().rsplit_once('#')?;
    let n = n.parse().ok()?;
    if head.contains(char::is_whitespace) {
        return None;
    }
    let repo = (!head.is_empty() && !head.eq_ignore_ascii_case("pr")).then_some(head);
    Some((repo, n))
}

fn repo_is(repo: &str, named: &str) -> bool {
    repo == named || repo.rsplit_once('/').is_some_and(|(_, n)| n == named)
}

/// The merges of `ticket` a line is about, `None` while they are not all in:
/// without a PR in `ref`, an open pull request naming the ticket means the
/// work is not merged yet.
fn merges<'a>(seen: &'a Seen, ticket: &str, line: &Line) -> Option<Vec<&'a Track>> {
    let named = line.reff.as_deref().and_then(pr_ref);
    let tracks: Vec<&Track> = seen
        .p
        .tracks()
        .iter()
        .filter(|t| t.ticket == ticket && t.merged_ms > line.since)
        .filter(|t| {
            named.is_none_or(|(repo, pr)| t.pr == pr && repo.is_none_or(|r| repo_is(&t.repo, r)))
        })
        .collect();
    let open = named.is_none()
        && seen.p.state.values().any(|r| {
            r.open
                .iter()
                .any(|p| p.trusted && p.refs.iter().any(|x| x == ticket))
        });
    (!tracks.is_empty() && !open).then_some(tracks)
}

/// The newest `n` completed runs of main, started after the line's time, all
/// passed; the repository it says so of.
fn ci_green(seen: &Seen, line: &Line, n: usize) -> Option<String> {
    let state = seen.raw.get("state")?.as_object()?;
    let named = line.reff.as_deref().map(|r| {
        let r = r.trim();
        r.split_once('#').map_or(r, |(repo, _)| repo)
    });
    let repo = match named.filter(|r| valid_repo(r)) {
        Some(r) => r,
        None if state.len() == 1 => state.keys().next()?,
        None => return None,
    };
    let saved = state.get(repo)?;
    // a repository PERISCOPE could not read says nothing
    if saved.get("error").is_some_and(|e| !e.is_null()) {
        return None;
    }
    // seam: lane X1 (ledger/x1-periscope-state) saves `main_runs`, newest
    // first, at most 20, `pending` for a run not finished. Without it this
    // check never holds.
    let mut runs: Vec<(i64, &str)> = saved
        .get("main_runs")?
        .as_array()?
        .iter()
        .filter_map(|r| Some((r.get("created")?.as_i64()?, r.get("conclusion")?.as_str()?)))
        .filter(|(at, c)| *at > line.since && !matches!(*c, "skipped" | "neutral"))
        .collect();
    runs.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    (runs.len() >= n && runs[..n].iter().all(|(_, c)| *c == "success")).then(|| repo.to_owned())
}

/// What shows the check holds, or `None` when it does not (or cannot be
/// told).
fn holds(seen: &Seen, ticket: &str, line: &Line) -> Option<String> {
    let pr = |t: &Track| format!("{}#{}", t.repo, t.pr);
    match line.check {
        Check::Merged => merges(seen, ticket, line)?.last().map(|t| pr(t)),
        Check::Live => {
            let all = merges(seen, ticket, line)?;
            if all.iter().any(|t| t.live_ms.is_none()) {
                return None;
            }
            all.last().map(|t| pr(t))
        }
        Check::CiGreen(n) => ci_green(seen, line, n).map(|repo| format!("{repo} main")),
    }
}

/// `YYYY-MM-DD` as the start of that day (UTC, ms).
fn day_ms(s: &str) -> Option<i64> {
    let mut p = s.split('-');
    let (y, m, d) = (p.next()?, p.next()?, p.next()?);
    Some(days_from_civil(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?) * DAY_MS)
}

/// When the line with this text first carried this check.
fn written_ms(it: &ItemState, line: &Value) -> i64 {
    it.history
        .iter()
        .find(|h| {
            let fields = match &h.ev {
                Event::Created { fields, .. } => fields,
                Event::Patched { set, .. } | Event::KindChanged { set, .. } => set,
                _ => return false,
            };
            fields
                .get("acceptance")
                .and_then(Value::as_array)
                .is_some_and(|a| {
                    a.iter().any(|x| {
                        x.get("text") == line.get("text") && x.get("check") == line.get("check")
                    })
                })
        })
        .map_or(it.created.t, |h| h.meta.t)
}

/// When the line was last taken from done back to open (ms), by anyone.
fn unticked_ms(it: &ItemState, line: &Value) -> i64 {
    let (mut was, mut at) = (false, 0);
    for (h, x) in standing::line_history(it, line) {
        let Some(x) = x else { continue };
        let done = x.get("done").and_then(Value::as_bool) == Some(true);
        if was && !done {
            at = h.meta.t;
        }
        was = done;
    }
    at
}

/// The open tickets with a line whose check still has to be run.
fn candidates(v: &View, now: i64) -> Vec<Candidate> {
    let mut out = Vec::new();
    for it in v.items.values() {
        if it.voided || it.closed.is_some() || !kinds::is_ticket(&it.kind) {
            continue;
        }
        let Some(list) = it.fields.get("acceptance").and_then(Value::as_array) else {
            continue;
        };
        if !list.iter().any(|l| l.get("check").is_some()) {
            continue;
        }
        let reopened = it
            .history
            .iter()
            .rfind(|h| matches!(h.ev, Event::Reopened { .. }))
            .map_or(0, |h| h.meta.t);
        let ticks = standing::ticks(v, it);
        let lines: Vec<Line> = list
            .iter()
            .enumerate()
            .filter_map(|(at, l)| {
                let check = Check::parse(l.get("check")?.as_str()?)?;
                // already settled by FlynnOS or confirmed by Flynn
                if ticks
                    .iter()
                    .any(|t| t.n == at + 1 && t.standing.how != "said")
                {
                    return None;
                }
                // an untick wins until something newer happens
                let mut since = reopened.max(unticked_ms(it, l));
                // a CI result says something only about runs after the line
                // was written, and is judged on its date
                if let Check::CiGreen(_) = check {
                    let due = l.get("due").and_then(Value::as_str).and_then(day_ms);
                    if due.is_some_and(|d| d > now) {
                        return None;
                    }
                    since = since.max(written_ms(it, l));
                }
                Some(Line {
                    at,
                    check,
                    reff: l.get("ref").and_then(Value::as_str).map(str::to_owned),
                    since,
                })
            })
            .collect();
        if !lines.is_empty() {
            out.push(Candidate {
                id: it.id,
                version: it.version,
                acceptance: list.clone(),
                lines,
            });
        }
    }
    out
}

/// The task: the kernel and where PERISCOPE keeps what it saw.
pub struct Task<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    state: PathBuf,
    who: Principal,
    tag: String,
    writes: u64,
    /// ticket -> the version at which a refused write was already logged
    refused: BTreeMap<u64, u32>,
}

impl<S: disc::Store> Task<S>
where
    S::Error: std::fmt::Debug,
{
    /// `tag` marks this run's session and idempotency keys; it differs at
    /// every start.
    pub fn new(tron: Arc<Tron<S>>, state: PathBuf, tag: String) -> Task<S> {
        Task {
            tron,
            state,
            who: Principal::connector(AGENT, tag.as_str()),
            tag,
            writes: 0,
            refused: BTreeMap::new(),
        }
    }

    fn seen(&self) -> Option<Seen> {
        let raw: Value = serde_json::from_str(&read_periscope_state(&self.state)?).ok()?;
        let p = Periscope::from_saved(&raw);
        Some(Seen { raw, p })
    }

    /// Look once. Returns how many lines were ticked.
    pub fn pass(&mut self) -> usize {
        let Some(seen) = self.seen() else {
            return 0;
        };
        let found = self.tron.reader().read(candidates);
        let open: BTreeSet<u64> = found.iter().map(|c| c.id).collect();
        self.refused.retain(|id, _| open.contains(id));
        let (mut ticked, mut wrote) = (0, 0);
        for mut c in found {
            if wrote == MAX_WRITES {
                break;
            }
            let ticket = display(c.id);
            let mut n = 0;
            for line in &c.lines {
                let Some(shown) = holds(&seen, &ticket, line) else {
                    continue;
                };
                let Some(o) = c.acceptance.get_mut(line.at).and_then(Value::as_object_mut) else {
                    continue;
                };
                o.insert("done".into(), json!(true));
                o.insert("how".into(), json!(line.check.how()));
                o.entry("ref").or_insert_with(|| json!(shown));
                n += 1;
            }
            if n == 0 {
                continue;
            }
            match self.write(&ticket, c.version, c.acceptance) {
                Ok(()) => {
                    ticked += n;
                    wrote += 1;
                }
                Err(why) => {
                    if self.refused.insert(c.id, c.version) != Some(c.version) {
                        logging::warn(
                            "standing check not written",
                            &[("item", &ticket), ("why", &why)],
                        );
                    }
                }
            }
        }
        ticked
    }

    fn write(&mut self, id: &str, version: u32, acceptance: Vec<Value>) -> Result<(), String> {
        let ops = json!([{"op":"update","id":id,"expected_version":format!("v:{version}"),
            "set":{"acceptance":acceptance},"reason":"a FlynnOS check held"}]);
        self.writes += 1;
        let key = format!("{}-{}", self.tag, self.writes);
        let short = |s: String| s.chars().take(300).collect::<String>();
        let plan = self
            .tron
            .plan(&self.who, &ops, None)
            .map_err(|r| short(format!("refused: {:?}", r.problems)))?;
        match self.tron.apply(&self.who, plan.n, &key) {
            Ok(Done::Applied(_)) => Ok(()),
            Ok(_) => Err("the ledger took it for a repeat".into()),
            Err(ApplyErr::Failed { failure, .. }) => {
                Err(short(format!("{}: {}", failure.code, failure.message)))
            }
            Err(e) => Err(short(format!("{e:?}"))),
        }
    }
}

/// Run [`Task::pass`] on its own thread until shutdown.
pub fn spawn<S>(
    tron: Arc<Tron<S>>,
    state: PathBuf,
    shutdown: Shutdown,
) -> std::io::Result<JoinHandle<()>>
where
    S: disc::Store + Send + Sync + 'static,
    S::Error: std::fmt::Debug,
{
    let tag = format!(
        "standing-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    );
    std::thread::Builder::new()
        .name("standing".into())
        .spawn(move || {
            let mut task = Task::new(tron, state, tag);
            loop {
                let n = task.pass();
                if n > 0 {
                    logging::info("standing checks", &[("ticked", &n.to_string())]);
                }
                if shutdown.sleep(TICK) {
                    break;
                }
            }
        })
}

#[cfg(test)]
mod tests {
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
        let dir =
            std::env::temp_dir().join(format!("flynnos-standing-{name}-{}", std::process::id()));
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
}
