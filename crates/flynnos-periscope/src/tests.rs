//! Synthetic repositories only (`example/app`, `example/lab`).

use super::*;
use std::hash::{Hash, Hasher};

const T0: &str = "2026-01-10T12:00:00Z";

fn ms(s: &str) -> i64 {
    parse_time(s).unwrap()
}

/// A fake GitHub. `set` takes every PR and every run of a repository and
/// serves them the way the six lists ask: open PRs, closed PRs, main's runs
/// (filtered by branch only, so the crate's own guards are what keep pull
/// request and fork runs out), all runs, releases, scheduled runs. Counts calls and 304s.
#[derive(Default)]
struct Fake {
    pages: HashMap<String, (String, String)>,
    fail: Option<String>,
    /// Paths holding this text answer 403 (a token without Contents read).
    forbid: Option<String>,
    calls: usize,
    not_modified: usize,
    /// Reads of the pull request `/pulls/2` (its merge state).
    pr2_reads: usize,
    /// Every path read, in order.
    paths: Vec<String>,
}

fn etag_of(body: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut h);
    format!("\"{:x}\"", h.finish())
}

impl Fake {
    fn put(&mut self, path: String, body: String) {
        let e = etag_of(&body);
        self.pages.insert(path, (e, body));
    }

    fn set(&mut self, repo: &str, prs: Value, runs: Value, rels: Value) {
        let cfg = RepoCfg::new(repo, "t");
        let [open, closed, main, all, rel] = cfg.paths();
        let sched: Vec<Value> = runs
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["head_branch"] == "main" && r["event"] == "schedule")
            .cloned()
            .collect();
        let prs = prs.as_array().cloned().unwrap_or_default();
        let runs = runs.as_array().cloned().unwrap_or_default();
        let (o, c): (Vec<Value>, Vec<Value>) = prs.into_iter().partition(|p| p["state"] == "open");
        let m: Vec<Value> = runs
            .iter()
            .filter(|r| r["head_branch"] == "main")
            .cloned()
            .collect();
        self.put(open, Value::Array(o).to_string());
        self.put(closed, Value::Array(c).to_string());
        self.put(main, json!({ "workflow_runs": m }).to_string());
        self.put(all, json!({ "workflow_runs": runs }).to_string());
        self.put(rel, rels.to_string());
        self.put(
            cfg.sched_path(),
            json!({ "workflow_runs": sched }).to_string(),
        );
        // every workflow a run names is listed, active, numbered by its
        // first run; `set_workflows` replaces the list
        let mut names: Vec<String> = Vec::new();
        for r in &runs {
            let n = r["name"].as_str().unwrap_or("workflow").to_string();
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let wfs: Vec<Value> = names
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"id": 100 + i as u64, "name": n, "state": "active"}))
            .collect();
        self.set_workflows(repo, &wfs, wfs.len());
    }

    /// The workflow list of `repo`: `total` is what GitHub says it holds.
    fn set_workflows(&mut self, repo: &str, wfs: &[Value], total: usize) {
        let cfg = RepoCfg::new(repo, "t");
        self.put(
            cfg.workflows_path(),
            json!({"total_count": total, "workflows": wfs}).to_string(),
        );
    }
}

impl Http for Fake {
    fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Resp, String> {
        self.calls += 1;
        self.paths.push(path.to_string());
        if path.ends_with("/pulls/2") {
            self.pr2_reads += 1;
        }
        if let Some(f) = &self.fail
            && path.contains(f.as_str())
        {
            return Ok(Resp {
                status: 502,
                etag: None,
                body: String::new(),
                retry_after_s: None,
            });
        }
        if let Some(f) = &self.forbid
            && path.contains(f.as_str())
        {
            return Ok(Resp {
                status: 403,
                etag: None,
                body: "secret-looking-body".to_string(),
                retry_after_s: None,
            });
        }
        let Some((e, b)) = self.pages.get(path) else {
            return Ok(Resp {
                status: 404,
                etag: None,
                body: String::new(),
                retry_after_s: None,
            });
        };
        if etag == Some(e.as_str()) {
            self.not_modified += 1;
            return Ok(Resp {
                status: 304,
                etag: Some(e.clone()),
                body: String::new(),
                retry_after_s: None,
            });
        }
        Ok(Resp {
            status: 200,
            etag: Some(e.clone()),
            body: b.clone(),
            retry_after_s: None,
        })
    }
}

fn pr(n: u64, title: &str, state: &str, merged: Option<&str>) -> Value {
    json!({"number": n, "title": title, "state": state, "draft": false,
           "merged_at": merged, "user": {"login": "bot"}, "head": {"ref": format!("b-{n}-ft-7")},
           "updated_at": merged.unwrap_or(T0), "body": "Sea: FT-7",
           "merge_commit_sha": format!("abc{n:037x}")})
}

/// A run on `branch`; `event` push from the repo itself unless said.
fn run(id: u64, branch: &str, status: &str, concl: Option<&str>, at: &str) -> Value {
    json!({"id": id, "name": "ci", "head_branch": branch, "event": "push",
           "head_repository": {"full_name": "example/app"},
           "status": status, "conclusion": concl, "created_at": at, "updated_at": at,
           "html_url": format!("https://example.invalid/run/{id}")})
}

fn two() -> Vec<RepoCfg> {
    vec![
        RepoCfg::new("example/app", "core"),
        RepoCfg::new("example/lab", "lab"),
    ]
}

fn lines(b: &Value) -> Vec<String> {
    b["since"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["line"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn times_parse_like_github_writes_them() {
    assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_time("1970-01-02T00:00:01Z"), Some(86_401_000));
    assert_eq!(parse_time("2000-03-01T00:00:00Z"), Some(951_868_800_000));
    assert_eq!(
        parse_time("2026-12-09T17:42:09.123Z"),
        parse_time("2026-12-09T17:42:09+00:00")
    );
    assert!(parse_time("2024-02-29T00:00:00Z").is_some());
    assert_eq!(parse_time("2026-02-29T00:00:00Z"), None);
    assert_eq!(parse_time("2026-04-31T00:00:00Z"), None);
    assert_eq!(parse_time("2026-12-09 17:42:09Z"), None);
    assert_eq!(parse_time("2026-13-09T17:42:09Z"), None);
    assert_eq!(parse_time("2026-12-09T17:42:09-07:00"), None);
    assert_eq!(parse_time(""), None);
}

#[test]
fn ticket_references_are_whole_ids_only() {
    assert_eq!(
        ft_refs("Fix (FT-12, FT-3) and FT-12 again; see ft-4"),
        vec!["FT-12", "FT-3", "FT-4"]
    );
    assert!(ft_refs("XFT-1 FT- FT-2a FT_3 aFT-5").is_empty());
    assert_eq!(ft_refs("branch ft/FT-07-x"), vec!["FT-7"]);
    assert_eq!(ft_refs("FT-9"), vec!["FT-9"]);
    assert!(ft_refs("FT-0000").is_empty());
}

#[test]
fn only_the_title_and_closing_lines_may_move_a_ticket() {
    // title ids move; a passing mention in the body does not
    assert_eq!(
        closing_refs("add x (FT-5)", "Sea: FT-7\nsee also FT-8"),
        vec!["FT-5"]
    );
    assert!(closing_refs("add x", "relates to FT-7, not Closes FT-8 here").is_empty());
    // Closes / Fixes / Resolves lines, any case, list marker, colon, lists
    let body = "intro FT-1\n- Closes FT-2\n* fixes: FT-3, FT-4 and FT-5.\nRESOLVED FT-6 (FT-9)\n> Fix FT-2";
    assert_eq!(
        closing_refs("t (FT-5)", body),
        vec!["FT-5", "FT-2", "FT-3", "FT-4", "FT-6"]
    );
    // the keyword must start the line, and ids must follow it
    assert!(closing_refs("t", "This closes FT-1\nCloses the loop FT-2\nCloses").is_empty());
}

/// REC-13, FT-1667: what links a pull request and may move a ticket.
#[test]
fn only_a_named_form_links_and_moves_a_ticket() {
    // this repository's own habit
    assert_eq!(
        closing_refs("web: small links (FT-1781, FT-1677) (#981)", ""),
        ["FT-1781", "FT-1677"]
    );
    assert_eq!(
        closing_refs("kora: two (FT-1235 part 1, ft-1234).", ""),
        ["FT-1235", "FT-1234"]
    );
    assert_eq!(closing_refs("FT-1, FT-2: quiet logs", ""), ["FT-1", "FT-2"]);
    assert_eq!(closing_refs("Fixes ft-3: a crash", ""), ["FT-3"]);
    assert_eq!(
        closing_refs("t", "Part of FT-4.\n- part of: ft-5 and FT-6"),
        ["FT-4", "FT-5", "FT-6"]
    );
    // a second closing phrase on the line; a bare id after a full stop is not read
    assert_eq!(
        closing_refs(
            "t",
            "Fixes FT-1649, FT-1668, FT-1662, FT-1705. Part of FT-1791 (items 2 and 3). FT-1650 is not fixed here."
        ),
        ["FT-1649", "FT-1668", "FT-1662", "FT-1705", "FT-1791"]
    );
    // a remark in brackets does not end the list
    assert_eq!(
        closing_refs("t", "Fixes FT-1 (item 2), FT-3"),
        ["FT-1", "FT-3"]
    );
    // other words in the bracket group that ends a title
    assert_eq!(
        closing_refs("add pages (Codex C8, FT-1035) (#412)", ""),
        ["FT-1035"]
    );
    // a mention, a revert and a code fence count for nothing
    for title in [
        "Revert FT-9",
        "Revert \"web: links (FT-9)\" (#981)",
        "revert: links (FT-9)",
        "undo what FT-9 did",
        "links (see FT-9) again",
    ] {
        assert!(
            closing_refs(title, "after FT-8, see Part of FT-7").is_empty(),
            "{title}"
        );
    }
    let fenced = "```text\nFixes FT-1\n```\n> ~~~~\n> Closes FT-2\n> ~~~\n> Part of FT-3\n> ~~~~\nFixes FT-4\n````\nFixes FT-5";
    assert_eq!(closing_refs("t", fenced), ["FT-4"]);
    // a branch named for a ticket links it and does not move it
    let mut one = pr(1, "no ids here", "open", None);
    one["head"]["ref"] = json!("ft-21-fix");
    one["body"] = json!("see FT-22\nCloses FT-23");
    let got = parse_pulls(&json!([one]).to_string()).unwrap();
    assert_eq!(got[0].refs, ["FT-23", "FT-21"]);
    assert_eq!(got[0].closes, ["FT-23"]);
}

#[test]
fn an_unknown_merge_state_is_read_again_only_after_a_delay() {
    let old = |mut p: Value| {
        p["created_at"] = json!("2026-01-08T12:00:00Z");
        p["head"]["repo"] = json!({"full_name": "example/app"});
        p["base"] = json!({"repo": {"full_name": "example/app"}});
        p
    };
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([old(pr(2, "stuck", "open", None))]),
        json!([]),
        json!([]),
    );
    gh.put(
        "/repos/example/app/pulls/2".into(),
        json!({"mergeable_state": "unknown"}).to_string(),
    );
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let t = ms(T0);
    p.poll(&mut gh, t);
    assert_eq!(gh.pr2_reads, 1);
    // the next polls do not read the unknown PR again
    p.poll(&mut gh, t + 60_000);
    p.poll(&mut gh, t + 120_000);
    assert_eq!(gh.pr2_reads, 1);
    // it survives a restart: still waiting out the delay
    let mut q = Periscope::from_saved(&p.to_json());
    q.poll(&mut gh, t + 180_000);
    assert_eq!(gh.pr2_reads, 1);
    // after the delay it is read again, and a real state replaces the wait
    gh.put(
        "/repos/example/app/pulls/2".into(),
        json!({"mergeable_state": "dirty"}).to_string(),
    );
    q.poll(&mut gh, t + MERGE_UNKNOWN_MS + 60_000);
    assert_eq!(gh.pr2_reads, 2);
    let b = q.brief_section(0, t + MERGE_UNKNOWN_MS + 60_000, None);
    assert_eq!(b["stale_prs"][0]["state"], "conflicting", "{b}");
}

#[test]
fn outside_titles_are_one_short_line() {
    assert_eq!(clean("  a\nb\tc\u{7}  "), "a b c");
    assert_eq!(clean("x\u{202e}y\u{200b}z"), "x y z");
    let long = "x".repeat(500);
    let c = clean(&long);
    assert_eq!(c.chars().count(), TITLE_CHARS);
    assert!(c.ends_with('…'));
}

#[test]
fn a_merge_is_reported_once_and_etags_save_the_rate_limit() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([
            pr(1, "add x (FT-5)", "closed", Some("2026-01-10T11:00:00Z")),
            pr(2, "open one", "open", None)
        ]),
        json!([]),
        json!([]),
    );
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let now = ms(T0);
    let ev = p.poll(&mut gh, now);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].line(), "PR #1 merged in app (core): add x (FT-5)");
    match &ev[0].kind {
        // FT-7 is only the branch's name: linked, never moved
        EventKind::Merged { refs, closes, .. } => {
            assert_eq!(refs, &vec!["FT-5", "FT-7"]);
            assert_eq!(closes, &vec!["FT-5"]);
        }
        k => panic!("{k:?}"),
    }
    // nothing changed: six 304s, no new events
    assert!(p.poll(&mut gh, now + 60_000).is_empty());
    assert_eq!(gh.not_modified, 6);
    // the first poll also read the workflow list (once an hour, no more)
    assert_eq!(gh.calls, 13);
    // a new merge appears
    gh.set(
        "example/app",
        json!([
            pr(2, "open one", "closed", Some("2026-01-10T12:01:30Z")),
            pr(1, "add x (FT-5)", "closed", Some("2026-01-10T11:00:00Z"))
        ]),
        json!([]),
        json!([]),
    );
    let ev = p.poll(&mut gh, now + 120_000);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].key(), "example/app#2:merged");
    assert_eq!(p.brief_section(0, now, None)["open_prs_total"], 0);
}

#[test]
fn a_first_look_reaches_back_one_day_only() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([
            pr(1, "old", "closed", Some("2026-01-08T12:00:00Z")),
            pr(2, "closed unmerged", "closed", None)
        ]),
        json!([]),
        json!([{"tag_name": "v1", "published_at": "2026-01-10T10:00:00Z", "draft": false},
               {"tag_name": "v2-draft", "published_at": "2026-01-10T10:30:00Z", "draft": true}]),
    );
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let ev = p.poll(&mut gh, ms(T0));
    let l: Vec<String> = ev.iter().map(Event::line).collect();
    assert_eq!(l, vec!["app released v1"]);
}

#[test]
fn a_late_event_within_the_slack_is_still_reported_once() {
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), json!([]), json!([]));
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    p.poll(&mut gh, ms(T0));
    // a merge stamped 30 min before the last poll shows up only now
    gh.set(
        "example/app",
        json!([
            pr(4, "late", "closed", Some("2026-01-10T11:30:00Z")),
            pr(3, "too old", "closed", Some("2026-01-10T10:30:00Z"))
        ]),
        json!([]),
        json!([]),
    );
    let ev = p.poll(&mut gh, ms(T0) + 60_000);
    assert_eq!(
        ev.iter().map(Event::key).collect::<Vec<_>>(),
        vec!["example/app#4:merged"]
    );
    assert!(p.poll(&mut gh, ms(T0) + 120_000).is_empty());
}

#[test]
fn main_red_then_green_and_only_mains_own_pushes_count() {
    let mut gh = Fake::default();
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let mut fork = run(
        9,
        "main",
        "completed",
        Some("failure"),
        "2026-01-10T11:40:00Z",
    );
    fork["event"] = json!("pull_request");
    fork["head_repository"]["full_name"] = json!("stranger/app");
    let mut pr_run = run(
        10,
        "main",
        "completed",
        Some("failure"),
        "2026-01-10T11:45:00Z",
    );
    pr_run["event"] = json!("pull_request");
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                3,
                "main",
                "completed",
                Some("success"),
                "2026-01-10T11:00:00Z"
            ),
            run(
                4,
                "feature",
                "completed",
                Some("failure"),
                "2026-01-10T11:30:00Z"
            ),
            fork,
            pr_run
        ]),
        json!([]),
    );
    assert!(
        p.poll(&mut gh, ms(T0)).is_empty(),
        "green at first look is quiet"
    );
    assert_eq!(p.brief_section(0, ms(T0), None)["main_red"], json!([]));
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                5,
                "main",
                "completed",
                Some("failure"),
                "2026-01-10T12:02:00Z"
            ),
            run(6, "main", "in_progress", None, "2026-01-10T12:03:00Z"),
            run(
                3,
                "main",
                "completed",
                Some("success"),
                "2026-01-10T11:00:00Z"
            )
        ]),
        json!([]),
    );
    let ev = p.poll(&mut gh, ms(T0) + 240_000);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].line(), "CI red on app's main (ci)");
    let b = p.brief_section(0, ms(T0) + 240_000, None);
    assert_eq!(b["main_red"], json!([{"repo": "app", "workflow": "ci"}]));
    assert_eq!(b["runs"]["running"], 1);
    assert!(
        p.poll(&mut gh, ms(T0) + 300_000).is_empty(),
        "still red: nothing new"
    );
    // a re-run of an older run finishing late decides nothing, and a run
    // cancelled with no newer one is as bad as a failure (FT-1357), so it
    // stays red; a newer success turns it green
    let mut rerun = run(
        3,
        "main",
        "completed",
        Some("success"),
        "2026-01-10T11:00:00Z",
    );
    rerun["updated_at"] = json!("2026-01-10T12:30:00Z");
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                8,
                "main",
                "completed",
                Some("cancelled"),
                "2026-01-10T12:20:00Z"
            ),
            run(
                5,
                "main",
                "completed",
                Some("failure"),
                "2026-01-10T12:02:00Z"
            ),
            rerun
        ]),
        json!([]),
    );
    assert!(p.poll(&mut gh, ms(T0) + 1_900_000).is_empty());
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                11,
                "main",
                "completed",
                Some("success"),
                "2026-01-10T12:40:00Z"
            ),
            run(
                5,
                "main",
                "completed",
                Some("failure"),
                "2026-01-10T12:02:00Z"
            )
        ]),
        json!([]),
    );
    let ev = p.poll(&mut gh, ms(T0) + 2_500_000);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].line(), "CI green again on app's main (ci)");
    assert_eq!(p.brief_section(0, 0, None)["main_red"], json!([]));
}

#[test]
fn a_workflow_gone_while_red_drops_out_after_two_weeks() {
    let mut gh = Fake::default();
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    gh.set(
        "example/app",
        json!([]),
        json!([run(
            5,
            "main",
            "completed",
            Some("failure"),
            "2026-01-10T11:00:00Z"
        )]),
        json!([]),
    );
    p.poll(&mut gh, ms(T0));
    assert_eq!(
        p.brief_section(0, 0, None)["main_red"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    gh.set("example/app", json!([]), json!([]), json!([]));
    // a list cut short cannot say it is gone: the two weeks still apply
    gh.set_workflows("example/app", &[], 5);
    p.poll(&mut gh, ms(T0) + WORKFLOW_GONE_MS - 3_600_001);
    assert_eq!(
        p.brief_section(0, 0, None)["main_red"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    p.poll(&mut gh, ms(T0) + WORKFLOW_GONE_MS);
    assert_eq!(p.brief_section(0, 0, None)["main_red"], json!([]));
}

/// GitHub keeps listing the old runs of a deleted workflow. It leaves the red
/// list only on proof: a whole, non-empty list that does not hold its number.
#[test]
fn regression_2010_only_a_whole_list_without_its_number_drops_a_red_workflow() {
    // shown under its own run-name, or under its name from before a rename
    let failed = |shown: &str| {
        let mut r = run(
            5,
            "main",
            "completed",
            Some("failure"),
            "2026-01-10T11:00:00Z",
        );
        r["name"] = json!(shown);
        r["workflow_id"] = json!(7);
        json!([r])
    };
    let other = wf(8, "docs", "active");
    let cases = [
        // shown name, the list, its total, still red
        (
            "Deploy by a synthetic run-name",
            vec![wf(7, "ci", "active")],
            1,
            true,
        ),
        (
            "ci-before-rename",
            vec![wf(7, "ci", "active"), other.clone()],
            2,
            true,
        ),
        ("ci", vec![], 0, true),
        ("ci", vec![other.clone()], 5, true),
        ("ci", vec![wf(7, "ci", "deleted")], 5, true),
        ("ci", vec![other.clone()], 1, false),
        ("ci", vec![wf(7, "ci", "deleted")], 1, false),
        // a new workflow took the old one's name
        ("ci", vec![wf(9, "ci", "active")], 1, false),
    ];
    for (shown, listed, total, red) in cases {
        let mut gh = Fake::default();
        let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
        gh.set("example/app", json!([]), failed(shown), json!([]));
        gh.set_workflows("example/app", &[wf(7, "ci", "active")], 1);
        p.poll(&mut gh, ms(T0));
        gh.set_workflows("example/app", &listed, total);
        // past the hour the list is kept for, then once more with that list
        for at in [3_600_001, 3_660_001] {
            p.poll(&mut gh, ms(T0) + at);
            let want = if red {
                json!([{"repo": "app", "workflow": shown}])
            } else {
                json!([])
            };
            assert_eq!(
                p.brief_section(0, 0, None)["main_red"],
                want,
                "{shown} {listed:?} {total}"
            );
        }
    }
}

#[test]
fn a_quiet_main_that_is_still_red_stays_red_and_case_does_not_matter() {
    let mut gh = Fake::default();
    // configured in another case than GitHub reports it
    let mut p = Periscope::new(vec![RepoCfg::new("Example/App", "core")]);
    let mut r = run(
        5,
        "main",
        "completed",
        Some("failure"),
        "2026-01-10T11:00:00Z",
    );
    r["head_repository"]["full_name"] = json!("example/app");
    gh.set("Example/App", json!([]), json!([r]), json!([]));
    assert_eq!(p.poll(&mut gh, ms(T0)).len(), 1);
    // a month later, nothing pushed since: main is still red
    p.poll(&mut gh, ms(T0) + 2 * WORKFLOW_GONE_MS);
    assert_eq!(
        p.brief_section(0, 0, None)["main_red"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_failing_repo_keeps_its_projection_and_says_why() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([pr(2, "open one", "open", None)]),
        json!([]),
        json!([]),
    );
    gh.set(
        "example/lab",
        json!([pr(9, "lab work", "open", None)]),
        json!([]),
        json!([]),
    );
    let mut p = Periscope::new(two());
    p.poll(&mut gh, ms(T0));
    gh.fail = Some("example/lab/actions".into());
    p.poll(&mut gh, ms(T0) + 60_000);
    let b = p.brief_section(0, ms(T0) + 90_000, None);
    assert_eq!(b["errors"][0]["repo"], "lab");
    assert!(
        b["errors"][0]["error"]
            .as_str()
            .unwrap()
            .contains("HTTP 502")
    );
    assert_eq!(b["open_prs_total"], 2, "the old projection stays");
    assert_eq!(b["age_s"], 90, "the oldest good poll counts");
}

#[test]
fn a_bad_reply_is_never_served_again_from_a_304() {
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), json!([]), json!([]));
    let cfg = RepoCfg::new("example/app", "core");
    gh.put(cfg.paths()[0].clone(), "not json".into());
    let mut p = Periscope::new(vec![cfg.clone()]);
    p.poll(&mut gh, ms(T0));
    assert!(
        p.state["example/app"]
            .error
            .as_deref()
            .unwrap()
            .contains("pulls")
    );
    assert!(
        p.cache.is_empty(),
        "nothing cached from a poll that did not parse"
    );
    gh.put(
        cfg.paths()[0].clone(),
        json!([pr(2, "o", "open", None)]).to_string(),
    );
    p.poll(&mut gh, ms(T0) + 60_000);
    assert_eq!(p.state["example/app"].error, None);
    assert_eq!(p.brief_section(0, 0, None)["open_prs_total"], 1);
}

#[test]
fn since_counts_from_when_it_was_noticed() {
    // an agent briefed at T; a merge at T-30 s is polled at T+30 s: its
    // next brief (since T) must still show it
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), json!([]), json!([]));
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    p.poll(&mut gh, ms(T0) - 60_000);
    gh.set(
        "example/app",
        json!([pr(1, "m", "closed", Some("2026-01-10T11:59:30Z"))]),
        json!([]),
        json!([]),
    );
    p.poll(&mut gh, ms(T0) + 30_000);
    assert_eq!(
        lines(&p.brief_section(ms(T0), ms(T0) + 40_000, None)),
        vec!["PR #1 merged in app (core): m"]
    );
    assert!(lines(&p.brief_section(ms(T0) + 30_000, ms(T0) + 40_000, None)).is_empty());
}

#[test]
fn brief_shows_the_newest_first_and_the_other_teams_prs() {
    let mut gh = Fake::default();
    // a branch of the repository itself: its title is shown (FT-1552)
    let own = |mut p: Value, repo: &str| {
        p["head"]["repo"] = json!({"full_name": repo});
        p["base"] = json!({"repo": {"full_name": repo}});
        p
    };
    // the first repository's merge is the newer one: order must still be by time
    gh.set(
        "example/app",
        json!([
            pr(1, "core merge", "closed", Some("2026-01-10T11:40:00Z")),
            own(pr(2, "core open", "open", None), "example/app")
        ]),
        json!([]),
        json!([]),
    );
    gh.set(
        "example/lab",
        json!([
            pr(5, "lab merge", "closed", Some("2026-01-10T11:30:00Z")),
            own(pr(6, "lab\nopen", "open", None), "example/lab")
        ]),
        json!([]),
        json!([]),
    );
    let mut p = Periscope::new(two());
    p.poll(&mut gh, ms(T0));
    let all = p.brief_section(0, ms(T0), None);
    assert_eq!(
        lines(&all),
        vec![
            "PR #1 merged in app (core): core merge",
            "PR #5 merged in lab (lab): lab merge"
        ]
    );
    assert_eq!(all["open_prs_total"], 2);
    assert!(all["source"].as_str().unwrap().contains("outside text"));
    let mine = p.brief_section(0, ms(T0), Some("core"));
    assert_eq!(
        mine["open_prs"],
        json!([{"repo": "lab", "team": "lab", "pr": 6,
                                         "title": "lab open", "draft": false}])
    );
    let evs: Vec<i64> = p.events().map(|e| e.at_ms).collect();
    assert!(
        evs.windows(2).all(|w| w[0] <= w[1]),
        "kept oldest first: {evs:?}"
    );
}

#[test]
fn a_restart_reports_nothing_twice_and_drops_removed_repos() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([
            pr(1, "m", "closed", Some("2026-01-10T11:00:00Z")),
            pr(2, "o", "open", None)
        ]),
        json!([run(
            5,
            "main",
            "completed",
            Some("failure"),
            "2026-01-10T11:50:00Z"
        )]),
        json!([]),
    );
    gh.set(
        "example/lab",
        json!([pr(5, "l", "closed", Some("2026-01-10T11:30:00Z"))]),
        json!([]),
        json!([]),
    );
    let mut p = Periscope::new(two());
    assert_eq!(p.poll(&mut gh, ms(T0)).len(), 3);
    let text = p.to_json().to_string();
    let saved: Value = serde_json::from_str(&text).unwrap();
    let mut q = Periscope::from_json(vec![RepoCfg::new("example/app", "core")], &saved);
    assert_eq!(q.events().count(), 2, "lab's event dropped with its repo");
    assert_eq!(q.brief_section(0, ms(T0), None)["open_prs_total"], 1);
    assert_eq!(
        q.brief_section(0, ms(T0), None)["main_red"],
        json!([{"repo": "app", "workflow": "ci"}])
    );
    // ETags are not saved: everything is read again, nothing reported again
    let before = gh.calls;
    assert!(q.poll(&mut gh, ms(T0) + 60_000).is_empty());
    assert_eq!(gh.calls - before, 7, "six lists and the workflow list");
    // an old or broken file starts fresh rather than failing
    assert_eq!(
        Periscope::from_json(two(), &json!({"periscope": 1}))
            .events()
            .count(),
        0
    );
    assert_eq!(
        Periscope::from_json(two(), &json!(null)).events().count(),
        0
    );
}

#[test]
fn more_than_five_hundred_events_then_a_replay_tell_nothing_twice() {
    let mut gh = Fake::default();
    let mut repos = Vec::new();
    for r in 0..20 {
        let name = format!("example/app{r}");
        let prs: Vec<Value> = (1..=30)
            .map(|n| pr(n, "m", "closed", Some("2026-01-10T11:30:00Z")))
            .collect();
        let rels: Vec<Value> = (1..=5)
            .map(|n| {
                json!({"tag_name": format!("v{n}"), "published_at": "2026-01-10T11:30:00Z",
                       "draft": false})
            })
            .collect();
        // one repository's nightly is bad: told with no look-back horizon
        let runs: Vec<Value> = if r == 0 {
            [(3, 9), (2, 8), (1, 7)]
                .map(|(id, day)| {
                    let mut x = nightly(id, day, "failure");
                    x["head_repository"]["full_name"] = json!(name);
                    x
                })
                .to_vec()
        } else {
            Vec::new()
        };
        gh.set(&name, json!(prs), json!(runs), json!(rels));
        repos.push(RepoCfg::new(&name, "core"));
    }
    let mut p = Periscope::new(repos.clone());
    let first = p.poll(&mut gh, ms(T0));
    assert!(first.len() > 700, "{}", first.len());
    assert_eq!(sched_kinds(&first).len(), 1);
    assert!(p.poll(&mut gh, ms(T0) + 60_000).is_empty());
    let saved: Value = serde_json::from_str(&p.to_json().to_string()).unwrap();
    let mut q = Periscope::from_json(repos, &saved);
    assert!(q.poll(&mut gh, ms(T0) + 120_000).is_empty());
}

#[test]
fn a_state_file_without_seen_times_loads_and_stale_keys_expire() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([pr(1, "m", "closed", Some("2026-01-10T11:30:00Z"))]),
        json!([]),
        json!([]),
    );
    let repos = vec![RepoCfg::new("example/app", "core")];
    // the old format: `seen` alone, no `seen_at`
    let old = json!({"periscope": 2, "seen": ["example/app@gone", "example/app#1:merged"]});
    let mut p = Periscope::from_json(repos.clone(), &old);
    assert!(p.poll(&mut gh, ms(T0)).is_empty());
    // the key nothing calls for waits from the first read, then goes
    let later = ms(T0) + SEEN_KEEP_MS - 1;
    p.poll(&mut gh, later);
    assert_eq!(p.to_json()["seen"].as_array().map(Vec::len), Some(2));
    p.poll(&mut gh, later + 1);
    let saved = p.to_json();
    assert_eq!(saved["seen"], json!(["example/app#1:merged"]));
    assert_eq!(saved["seen_at"], json!([later + 1]));
    assert_eq!(
        Periscope::from_json(repos, &saved).to_json()["seen_at"],
        saved["seen_at"]
    );
}

#[test]
fn events_round_trip_through_json() {
    let e = Event {
        repo: "example/app".into(),
        team: "core".into(),
        at_ms: 5,
        seen_ms: 9,
        kind: EventKind::MainRed {
            workflow: "ci".into(),
            url: "u".into(),
        },
    };
    assert_eq!(Event::from_json(&e.to_json()), Some(e));
    assert_eq!(Event::from_json(&json!({"kind": "other"})), None);
}

/// `brief` has no config at hand: the saved file alone gives the repos,
/// their teams and the unfinished runs.
#[test]
fn a_saved_file_alone_gives_the_same_brief_block() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([
            pr(1, "m", "closed", Some("2026-01-10T11:00:00Z")),
            pr(2, "o", "open", None)
        ]),
        json!([
            run(
                5,
                "main",
                "completed",
                Some("failure"),
                "2026-01-10T11:50:00Z"
            ),
            run(6, "feature", "in_progress", None, "2026-01-10T11:55:00Z"),
            run(7, "feature", "queued", None, "2026-01-10T11:56:00Z")
        ]),
        json!([]),
    );
    gh.set(
        "example/lab",
        json!([pr(5, "l", "open", None)]),
        json!([]),
        json!([]),
    );
    let mut p = Periscope::new(two());
    p.poll(&mut gh, ms(T0));
    let saved: Value = serde_json::from_str(&p.to_json().to_string()).unwrap();
    let q = Periscope::from_saved(&saved);
    assert_eq!(q.repos(), two().as_slice());
    let now = ms(T0) + 5_000;
    assert_eq!(
        q.brief_section(0, now, None),
        p.brief_section(0, now, None),
        "the saved file shows what the live watcher shows"
    );
    assert_eq!(
        q.brief_section(0, now, None)["runs"],
        json!({"running": 1, "queued": 1})
    );
    // an older file without "repos": teams come from the events
    let mut old = saved.clone();
    old.as_object_mut().unwrap().remove("repos");
    let r = Periscope::from_saved(&old);
    assert_eq!(r.repos().len(), 2);
    assert_eq!(
        r.repos()
            .iter()
            .find(|c| c.repo == "example/app")
            .map(|c| c.team.as_str()),
        Some("core")
    );
    // nothing readable: an empty watcher, never a panic
    assert!(Periscope::from_saved(&json!("junk")).repos().is_empty());
}

/// The Portal's view: red mains first, PRs newest first, runs counted,
/// the age is the oldest poll, and nothing is shown that was not saved.
#[test]
fn the_portal_section_lists_red_first_and_only_what_was_saved() {
    let mut gh = Fake::default();
    let mut lab_red = run(
        7,
        "main",
        "completed",
        Some("failure"),
        "2026-01-10T11:50:00Z",
    );
    lab_red["head_repository"] = json!({"full_name": "example/lab"});
    gh.set(
        "example/app",
        json!([
            pr(2, "older", "open", None),
            pr(9, "newer\u{7}x", "open", None)
        ]),
        json!([
            run(
                5,
                "main",
                "completed",
                Some("success"),
                "2026-01-10T11:50:00Z"
            ),
            run(6, "feature", "in_progress", None, "2026-01-10T11:55:00Z")
        ]),
        json!([]),
    );
    gh.set("example/lab", json!([]), json!([lab_red]), json!([]));
    let mut p = Periscope::new(two());
    p.poll(&mut gh, ms(T0));
    let saved: Value = serde_json::from_str(&p.to_json().to_string()).unwrap();
    let q = Periscope::from_saved(&saved);
    let now = ms(T0) + 90_000;
    let v = q.portal_section(now);
    assert_eq!(v["provenance"], "outside");
    assert_eq!(v["age_s"], 90);
    let repos = v["repos"].as_array().unwrap();
    assert_eq!(repos[0]["repo"], "example/lab", "red main first");
    assert_eq!(repos[0]["main_state"], "red");
    assert_eq!(repos[1]["main_state"], "green");
    let prs = repos[1]["open_prs"].as_array().unwrap();
    assert_eq!(prs[0]["pr"], 9, "newest first");
    assert_eq!(prs[0]["title"], "newer x", "outside text is cleaned");
    assert_eq!(repos[1]["runs"], json!({"running": 1, "queued": 0}));
    assert_eq!(repos[1]["open_prs_total"], 2);
    // never polled: no age, no invented state
    let cold = Periscope::new(two()).portal_section(now);
    assert_eq!(cold["age_s"], Value::Null);
    assert_eq!(cold["repos"][0]["main_state"], "unknown");
    assert_eq!(cold["repos"][0]["polled_age_s"], Value::Null);
}

#[test]
fn repo_names_refuse_dots_dots_anywhere() {
    for ok in ["example/app", "a-b/c_d.e", "a/b.c", "a/.hidden"] {
        assert!(valid_repo(ok), "{ok}");
    }
    for bad in [
        "a/..", "a/b..c", "../b", "a../b", "a/..b", "a/b..", "a/b/c", "a/b\n", "a/b%2e", "",
    ] {
        assert!(!valid_repo(bad), "{bad:?}");
    }
    assert!(valid_team("core") && !valid_team("a b") && !valid_team(""));
}

#[test]
fn the_saved_file_does_not_keep_author_or_branch() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([pr(2, "o", "open", None)]),
        json!([]),
        json!([]),
    );
    let mut p = Periscope::new(two());
    p.poll(&mut gh, ms(T0));
    let text = p.to_json().to_string();
    assert!(text.contains("\"open_prs\""));
    assert!(!text.contains("\"author\"") && !text.contains("\"branch\""));
    assert!(!text.contains("bot") && !text.contains("b-2"));
}

#[test]
fn event_lines_carry_the_dedupe_key() {
    let e = Event {
        repo: "example/app".into(),
        team: "core".into(),
        at_ms: 5,
        seen_ms: 9,
        kind: EventKind::Release { tag: "v1".into() },
    };
    assert_eq!(e.to_json()["key"], json!("example/app@v1"));
}

/// A saved file is outside text: `brief` must show only validated repos and
/// cleaned strings, whatever the file says.
#[test]
fn a_hostile_saved_file_shows_only_clean_text() {
    let evil = "x\u{202e}\n\u{1b}[31mred\u{0}";
    let saved = json!({
        "periscope": 2,
        "repos": [
            {"repo": "example/app", "team": evil, "main": "main"},
            {"repo": "../../etc/passwd", "team": "core"},
            {"repo": "no-slash", "team": "core"},
            {"repo": "a/b..c", "team": "core"},
            {"repo": "example/lab", "team": "lab", "main": "bad branch\n"},
        ],
        "state": {
            "example/app": {
                "polled": 1000, "error": evil,
                "open_prs": [{"pr": 1, "title": evil, "draft": false}],
                "runs": [],
            },
        },
        "main": {},
        "seen": [],
        "events": [{"repo": "example/app", "team": evil, "at": 5, "seen": 9,
                    "kind": "merged", "pr": 1, "title": evil, "refs": []}],
    });
    let p = Periscope::from_saved(&saved);
    let names: Vec<&str> = p.repos().iter().map(|c| c.repo.as_str()).collect();
    assert_eq!(names, ["example/app", "example/lab"]);
    assert_eq!(p.repos()[1].main, "main", "a bad branch name is dropped");
    let section = p.brief_section(0, 10_000, None).to_string();
    let lines: Vec<String> = p.events().map(Event::line).collect();
    for text in std::iter::once(section).chain(lines) {
        assert!(
            !text.contains('\u{202e}') && !text.contains('\u{1b}'),
            "{text}"
        );
        assert!(!text.contains("\\n") && !text.contains("\\u00"), "{text}");
    }
    // the repo list rebuilt from the state keys is validated too
    let only_state = json!({"periscope": 2, "state": {
        "example/app": {"polled": 1}, "../x/y": {"polled": 1}, "bad": {"polled": 1}}});
    let q = Periscope::from_saved(&only_state);
    assert_eq!(q.repos().len(), 1);
}

// ------------------------------------------------ jobs (FT-182)

fn job(name: &str, status: &str, runner: &str) -> Value {
    json!({"name": name, "status": status, "runner_name": runner,
           "labels": ["ubuntu-latest"], "started_at": "2026-01-10T11:56:00Z"})
}

#[test]
fn jobs_of_unfinished_runs_are_read_within_the_budget_and_saved() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                5,
                "main",
                "completed",
                Some("success"),
                "2026-01-10T11:50:00Z"
            ),
            run(6, "feature", "in_progress", None, "2026-01-10T11:55:00Z"),
            run(7, "feature", "queued", None, "2026-01-10T11:56:00Z")
        ]),
        json!([]),
    );
    let cfg = RepoCfg::new("example/app", "core");
    gh.put(
        cfg.jobs_path(6),
        json!({"jobs": [job("test", "in_progress", "runner-1"), job("lint", "completed", "runner-2")]})
            .to_string(),
    );
    gh.put(
        cfg.jobs_path(7),
        json!({"jobs": [job("build", "queued", "")]}).to_string(),
    );
    // no budget (the default): the six lists and the workflow list only
    let mut p = Periscope::new(vec![cfg.clone()]);
    p.poll(&mut gh, ms(T0));
    assert_eq!(gh.calls, 7);
    assert!(p.state["example/app"].jobs.is_empty());
    // a budget of one: only the newest unfinished run's jobs
    let mut p = Periscope::new(vec![cfg.clone()]);
    p.set_job_budget(1);
    let before = gh.calls;
    p.poll(&mut gh, ms(T0));
    assert_eq!(gh.calls - before, 8);
    let names: Vec<&str> = p.state["example/app"]
        .jobs
        .iter()
        .map(|j| j.name.as_str())
        .collect();
    assert_eq!(names, ["build"]);
    // enough budget: both runs; the finished run is never asked about
    let mut p = Periscope::new(vec![cfg.clone()]);
    p.set_job_budget(10);
    let before = gh.calls;
    p.poll(&mut gh, ms(T0));
    assert_eq!(gh.calls - before, 9);
    assert_eq!(p.state["example/app"].jobs.len(), 3);
    // saved: unfinished jobs only, labelled outside, read back the same
    let saved = p.to_json();
    assert_eq!(
        saved["provenance"],
        "outside: GitHub, observed by PERISCOPE"
    );
    let jobs = saved["state"]["example/app"]["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "the completed job is not saved");
    assert!(
        jobs.iter()
            .any(|j| j["runner"] == "runner-1" && j["job"] == "test")
    );
    let q = Periscope::from_saved(&saved);
    assert_eq!(q.state["example/app"].jobs.len(), 2);
    assert_eq!(q.to_json()["state"], saved["state"]);
}

#[test]
fn a_job_list_that_fails_does_not_fail_the_repository() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([pr(2, "o", "open", None)]),
        json!([run(
            6,
            "feature",
            "in_progress",
            None,
            "2026-01-10T11:55:00Z"
        )]),
        json!([]),
    );
    // no jobs page: a 404
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    p.set_job_budget(5);
    p.poll(&mut gh, ms(T0));
    let st = &p.state["example/app"];
    assert_eq!(st.error, None);
    assert!(st.jobs.is_empty());
    assert_eq!(st.open.len(), 1);
}

/// One poll of `example/app` with the given runs and job pages (run id,
/// reply body); whether the jobs came out as fully read.
fn jobs_read_after(runs: Vec<Value>, pages: Vec<(u64, Value)>, budget: usize) -> bool {
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), Value::Array(runs), json!([]));
    let cfg = RepoCfg::new("example/app", "core");
    for (id, body) in pages {
        gh.put(cfg.jobs_path(id), body.to_string());
    }
    let mut p = Periscope::new(vec![cfg]);
    p.set_job_budget(budget);
    p.poll(&mut gh, ms(T0));
    p.state["example/app"].jobs_read
}

fn open_run(id: u64) -> Value {
    run(
        id,
        "feature",
        "in_progress",
        None,
        &format!("2026-01-10T11:5{id}:00Z"),
    )
}

#[test]
fn jobs_read_is_true_only_when_every_unfinished_run_was_read_whole() {
    let one = json!({"total_count": 1, "jobs": [job("test", "in_progress", "r")]});
    // no unfinished runs: nothing to read, and that is a real "none", even with no budget
    let done = run(
        5,
        "main",
        "completed",
        Some("success"),
        "2026-01-10T11:50:00Z",
    );
    assert!(jobs_read_after(vec![done], vec![], 0));
    assert!(jobs_read_after(vec![], vec![], 0));
    // an unfinished run and every read succeeding
    assert!(jobs_read_after(
        vec![open_run(1)],
        vec![(1, one.clone())],
        5
    ));
    // budget 0 (the default): the jobs were not read
    assert!(!jobs_read_after(
        vec![open_run(1)],
        vec![(1, one.clone())],
        0
    ));
    // a budget too small for the unfinished runs
    assert!(!jobs_read_after(
        vec![open_run(1), open_run(2)],
        vec![(1, one.clone()), (2, one.clone())],
        1
    ));
    // more unfinished runs than MAX_JOB_RUNS, with budget and pages for all
    let many: Vec<Value> = (1..=(MAX_JOB_RUNS as u64 + 1)).map(open_run).collect();
    let pages: Vec<(u64, Value)> = (1..=(MAX_JOB_RUNS as u64 + 1))
        .map(|i| (i, one.clone()))
        .collect();
    assert!(!jobs_read_after(many, pages, 50));
    // exactly MAX_JOB_RUNS is still whole
    let some: Vec<Value> = (1..=MAX_JOB_RUNS as u64).map(open_run).collect();
    let pages: Vec<(u64, Value)> = (1..=MAX_JOB_RUNS as u64)
        .map(|i| (i, one.clone()))
        .collect();
    assert!(jobs_read_after(some, pages, 50));
    // a failed fetch (no page: a 404)
    assert!(!jobs_read_after(vec![open_run(1)], vec![], 5));
    // one of two fetches fails
    assert!(!jobs_read_after(
        vec![open_run(1), open_run(2)],
        vec![(1, one.clone())],
        5
    ));
    // a reply that is not a job list
    assert!(!jobs_read_after(
        vec![open_run(1)],
        vec![(1, json!({"message": "oops"}))],
        5
    ));
}

#[test]
fn a_cut_job_list_is_not_fully_read() {
    // the run has 3 jobs, the page holds 1: total_count says so
    let cut = json!({"total_count": 3, "jobs": [job("test", "in_progress", "r")]});
    assert!(!jobs_read_after(vec![open_run(1)], vec![(1, cut)], 5));
    // total_count equal to what came back: whole
    let whole = json!({"total_count": 2, "jobs": [
        job("test", "in_progress", "r"), job("lint", "queued", "")]});
    assert!(jobs_read_after(vec![open_run(1)], vec![(1, whole)], 5));
    // more jobs than PERISCOPE keeps: cut at MAX_JOBS
    let jobs: Vec<Value> = (0..MAX_JOBS + 1)
        .map(|i| job(&format!("j{i}"), "queued", ""))
        .collect();
    let big = json!({"total_count": jobs.len(), "jobs": jobs});
    assert!(!jobs_read_after(vec![open_run(1)], vec![(1, big)], 5));
    assert_eq!(
        jobs_total(&json!({"total_count": 7, "jobs": []}).to_string()),
        Some(7)
    );
    assert_eq!(jobs_total("{\"jobs\": []}"), None);
    assert_eq!(jobs_total("not json"), None);
}

#[test]
fn jobs_read_survives_a_save_and_an_older_file_reads_as_not_read() {
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), json!([open_run(1)]), json!([]));
    let cfg = RepoCfg::new("example/app", "core");
    gh.put(
        cfg.jobs_path(1),
        json!({"total_count": 1, "jobs": [job("test", "in_progress", "r")]}).to_string(),
    );
    let mut p = Periscope::new(vec![cfg]);
    p.set_job_budget(5);
    p.poll(&mut gh, ms(T0));
    let mut saved = p.to_json();
    assert_eq!(saved["state"]["example/app"]["jobs_read"], true);
    let q = Periscope::from_saved(&saved);
    assert!(q.state["example/app"].jobs_read);
    assert_eq!(q.to_json()["state"], saved["state"]);
    // not read saves as false and loads as false
    p.set_job_budget(0);
    p.poll(&mut gh, ms(T0) + 60_000);
    let saved_false = p.to_json();
    assert_eq!(saved_false["state"]["example/app"]["jobs_read"], false);
    assert!(!Periscope::from_saved(&saved_false).state["example/app"].jobs_read);
    // a file written before the key existed: absent reads as false, never as true
    saved["state"]["example/app"]
        .as_object_mut()
        .unwrap()
        .remove("jobs_read");
    assert!(!Periscope::from_saved(&saved).state["example/app"].jobs_read);
}

// ------------------------------------------------ ledger (FT-182, FT-185)

mod ledger_writes {
    use super::*;
    use crate::ledger::*;

    /// A PR whose branch lives in the repository itself.
    fn own(mut p: Value) -> Value {
        p["head"]["repo"] = json!({"full_name": "example/app"});
        p["base"] = json!({"repo": {"full_name": "example/app"}});
        p
    }

    /// A PR from a fork, by an author with this association.
    fn fork(mut p: Value, assoc: &str) -> Value {
        p["head"]["repo"] = json!({"full_name": "someone/app"});
        p["base"] = json!({"repo": {"full_name": "example/app"}});
        p["author_association"] = json!(assoc);
        p
    }

    fn watched() -> (Periscope, Vec<Event>) {
        let mut gh = Fake::default();
        // pr(): every body says "Sea: FT-7" (a mention) and every branch is
        // named for FT-7 (a link)
        gh.set(
            "example/app",
            json!([
                pr(1, "add x (FT-5)", "closed", Some("2026-01-10T11:00:00Z")),
                own(pr(2, "open one", "open", None)),
                pr(3, "closed unmerged (FT-9)", "closed", None),
                // a fork PR from anyone: never links while open
                fork(pr(4, "fork names (FT-8)", "open", None), "NONE"),
                // a fork PR from a collaborator: links
                fork(pr(6, "helper (FT-11)", "open", None), "COLLABORATOR")
            ]),
            json!([run(
                5,
                "main",
                "completed",
                Some("failure"),
                "2026-01-10T11:50:00Z"
            )]),
            json!([]),
        );
        let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
        let ev = p.poll(&mut gh, ms(T0));
        (p, ev)
    }

    #[test]
    fn a_pr_naming_tickets_links_them_and_a_merge_comments_its_number() {
        let (p, ev) = watched();
        assert_eq!(ev.len(), 2, "{ev:?}");
        let w = writes_for(&p, &ev, None);
        let keys: Vec<&str> = w.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "link:FT-7:example/app#2",
                "link:FT-11:example/app#6",
                "link:FT-7:example/app#6",
                "link:FT-5:example/app#1",
                "link:FT-7:example/app#1",
                "comment:FT-5:example/app#1:merged",
                "comment:FT-7:example/app#1:merged",
                "move:FT-5:example/app#1:merged",
            ],
            "a fork PR by anyone (#4) and an unmerged closed PR link nothing; no events \
             ticket, no event lines"
        );
        assert_eq!(
            w[5].1,
            Write::Comment {
                ticket: "FT-5".into(),
                body: "merged in example/app#1, sha abc000000000 (observed on GitHub by \
                       PERISCOPE; the title is outside text): add x (FT-5)"
                    .into(),
            }
        );
        assert_eq!(
            w[7].1,
            Write::Move {
                ticket: "FT-5".into()
            }
        );
        // with an events ticket: one line per meaningful event as well
        let w = writes_for(&p, &ev, Some("FT-100"));
        let lines: Vec<&Write> = w
            .iter()
            .filter(|(k, _)| k.starts_with("event:FT-100:"))
            .map(|(_, w)| w)
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(matches!(lines[1], Write::Comment { body, .. }
            if body.contains("CI red on app's main (ci)") && body.ends_with("https://example.invalid/run/5")));
        // a bad events ticket is ignored
        assert_eq!(writes_for(&p, &ev, Some("FT-0x")).len(), 8);
        // the trust survives a restart (brief and the ledger read the file)
        // (only open pull requests are saved; merged ones are not needed again)
        let q = Periscope::from_saved(&p.to_json());
        let open_links = |x: &Periscope| -> Vec<(String, Write)> {
            writes_for(x, &[], None)
                .into_iter()
                .filter(|(k, _)| !k.ends_with("#1"))
                .collect()
        };
        assert_eq!(open_links(&p).len(), 3);
        assert_eq!(open_links(&q), open_links(&p));
        // a later poll with nothing new: links only (the outbox drops done ones)
        assert!(
            writes_for(&p, &[], None)
                .iter()
                .all(|(k, _)| k.starts_with("link:"))
        );
    }

    #[test]
    fn only_links_and_comments_exist_and_the_plan_holds_one_link_op() {
        let plan = calls::plan_link("FT-5", "example/app", 1);
        let ops = plan["ops"].as_array().unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["op"], "link");
        assert_eq!(ops[0]["type"], "references");
        assert_eq!(ops[0]["to"], "gh:example/app#1");
        let c = calls::comment("FT-5", "b", "comment:FT-5:x");
        assert_eq!(c["idempotency_key"], idempotency_key("comment:FT-5:x"));
        assert_ne!(idempotency_key("a"), idempotency_key("b"));
        assert!(idempotency_key("x").len() <= 128);
        let reply = json!({"items": [{"id": "FT-5", "links": [
            {"type": "references", "to": "gh:example/app#1"}]}]});
        assert!(calls::found(&reply));
        assert!(calls::already_linked(&reply, "gh:example/app#1"));
        assert!(!calls::already_linked(&reply, "gh:example/app#2"));
        assert!(calls::gone(&json!({"error": {"code": "not_found"}})));
        assert!(!calls::gone(&json!({"error": {"code": "conflict"}})));
    }

    /// A `get` reply (view work) of one open ticket.
    fn got(kind: &str, status: &str) -> Value {
        json!({"items": [{"id": "FT-5", "kind": kind, "state": "open", "v": "v:3",
                          "fields": {"status": status}}]})
    }

    #[test]
    fn a_merge_moves_an_early_ticket_to_check_live_and_never_closes() {
        let set =
            |k: &str, s: &str| calls::move_set(&got(k, s)).map(|p| p["ops"][0]["set"].clone());
        assert_eq!(set("build", "doing"), Some(json!({"status": "review"})));
        assert_eq!(set("build", "todo"), Some(json!({"status": "review"})));
        assert_eq!(set("bug", "fixing"), Some(json!({"status": "review"})));
        assert_eq!(
            set("task", "backlog"),
            Some(json!({"status": "waiting", "waiting_on": "merged, check live"}))
        );
        // already moved, finished, or waiting on something else: untouched
        for (k, s) in [
            ("build", "review"),
            ("build", "done"),
            ("build", "waiting"),
            ("bug", "fixed"),
            ("task", "waiting"),
            ("task", "done"),
            ("epic", "active"),
            ("idea", "new"),
            ("chore", "doing"),
        ] {
            assert_eq!(set(k, s), None, "{k} {s}");
        }
        // a closed ticket is left alone, whatever its status says
        let mut closed = got("build", "doing");
        closed["items"][0]["state"] = json!("closed");
        assert_eq!(calls::move_set(&closed), None);
        // one update op, the version the read gave, and no close anywhere
        let plan = calls::move_set(&got("build", "doing")).unwrap();
        let ops = plan["ops"].as_array().unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["op"], "update");
        assert_eq!(ops[0]["expected_version"], "v:3");
        assert_eq!(ops[0]["id"], "FT-5");
    }

    #[test]
    fn a_deploy_stamp_and_a_compare_reply_are_read_strictly() {
        assert_eq!(
            parse_stamp("DeadBeefCafe 1699000000\n").as_deref(),
            Some("deadbeefcafe")
        );
        for bad in ["", "zz 1", "abc 1", "main 1", "\n"] {
            assert_eq!(parse_stamp(bad), None, "{bad:?}");
        }
        assert_eq!(compare_holds(r#"{"status":"ahead"}"#), Some(true));
        assert_eq!(compare_holds(r#"{"status":"identical"}"#), Some(true));
        assert_eq!(compare_holds(r#"{"status":"behind"}"#), Some(false));
        assert_eq!(compare_holds(r#"{"status":"diverged"}"#), Some(false));
        assert_eq!(compare_holds("{}"), None);
        assert_eq!(compare_holds("junk"), None);
    }

    #[test]
    fn a_merge_is_followed_until_the_deployed_build_holds_it() {
        let (mut p, ev) = watched();
        assert_eq!(ev.len(), 2);
        // PR 1 merged: FT-5 in its title (followed), FT-7 only in its branch
        let tracked: Vec<(&str, u64)> = p
            .tracks()
            .iter()
            .map(|t| (t.ticket.as_str(), t.pr))
            .collect();
        assert_eq!(tracked, [("FT-5", 1)]);
        let merge = format!("abc{:037x}", 1);
        let (old, new) = ("1111111111111111", "2222222222222222");
        let mut gh = Fake::default();
        gh.put(
            format!("/repos/example/app/compare/{merge}...{old}"),
            json!({"status": "behind"}).to_string(),
        );
        gh.put(
            format!("/repos/example/app/compare/{merge}...{new}"),
            json!({"status": "ahead"}).to_string(),
        );
        // the old build does not hold it; asking again about the same build is free
        assert!(p.check_deployed(&mut gh, old, 5_000).is_empty());
        let calls = gh.calls;
        assert!(p.check_deployed(&mut gh, old, 6_000).is_empty());
        assert_eq!(gh.calls, calls);
        assert!(
            writes_for(&p, &[], None)
                .iter()
                .all(|(k, _)| !k.starts_with("live:"))
        );
        // the new build does: the followed ticket goes live, once
        let live = p.check_deployed(&mut gh, new, 7_000);
        assert_eq!(live.len(), 1);
        assert!(p.check_deployed(&mut gh, new, 8_000).is_empty());
        let w = writes_for(&p, &[], None);
        let lives: Vec<&(String, Write)> =
            w.iter().filter(|(k, _)| k.starts_with("live:")).collect();
        assert_eq!(lives.len(), 1);
        assert_eq!(lives[0].0, "live:FT-5:example/app#1");
        assert!(matches!(&lives[0].1, Write::Comment { ticket, body }
            if ticket == "FT-5" && body.starts_with("live on ARCADE at sha 222222222222")));
        // it survives a restart (brief reads the saved file)
        let q = Periscope::from_saved(&p.to_json());
        assert_eq!(q.tracks(), p.tracks());
        assert!(q.tracks().iter().all(|t| t.live_ms == Some(7_000)));
        // GitHub not knowing the commit (404) or failing does not make it live
        let (mut p, _) = watched();
        let mut none = Fake::default();
        assert!(p.check_deployed(&mut none, new, 1).is_empty());
        let mut down = Fake {
            fail: Some("compare".into()),
            ..Fake::default()
        };
        let (mut p2, _) = watched();
        assert!(p2.check_deployed(&mut down, new, 1).is_empty());
        assert!(
            p2.tracks()
                .iter()
                .all(|t| t.live_ms.is_none() && t.deployed.is_none())
        );
    }

    #[test]
    fn open_prs_over_a_day_old_that_are_behind_or_in_conflict_show_in_the_brief() {
        let old = |mut p: Value, created: &str| {
            p["created_at"] = json!(created);
            p
        };
        let mut gh = Fake::default();
        gh.set(
            "example/app",
            json!([
                // old and conflicting, names FT-7 through its branch
                old(
                    own(pr(2, "conflicts", "open", None)),
                    "2026-01-08T12:00:00Z"
                ),
                // old and behind
                old(own(pr(3, "behind", "open", None)), "2026-01-09T08:00:00Z"),
                // old but clean
                old(own(pr(4, "clean", "open", None)), "2026-01-07T08:00:00Z"),
                // conflicting but new (under a day)
                old(own(pr(5, "fresh", "open", None)), "2026-01-10T11:00:00Z"),
                // no created_at: never called stale
                own(pr(6, "undated", "open", None)),
            ]),
            json!([]),
            json!([]),
        );
        let state = |s: &str| json!({"mergeable_state": s, "number": 1}).to_string();
        gh.put("/repos/example/app/pulls/2".into(), state("dirty"));
        gh.put("/repos/example/app/pulls/3".into(), state("behind"));
        gh.put("/repos/example/app/pulls/4".into(), state("clean"));
        gh.put("/repos/example/app/pulls/5".into(), state("dirty"));
        gh.put("/repos/example/app/pulls/6".into(), state("dirty"));
        let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
        p.poll(&mut gh, ms(T0));
        let b = p.brief_section(0, ms(T0), None);
        assert_eq!(b["stale_prs_total"], 2, "{b}");
        let rows = b["stale_prs"].as_array().unwrap();
        // the oldest first
        assert_eq!(rows[0]["pr"], 2);
        assert_eq!(rows[0]["state"], "conflicting");
        assert_eq!(rows[0]["ft"], json!(["FT-7"]));
        assert_eq!(rows[0]["age_h"], 48);
        assert_eq!(rows[1]["pr"], 3);
        assert_eq!(rows[1]["state"], "behind");
        // a young or undated PR was never even read
        assert!(!gh.pages.is_empty());
        // read again only after a while
        let calls = gh.calls;
        p.poll(&mut gh, ms(T0) + 60_000);
        let reads = |g: &Fake| g.calls;
        assert!(reads(&gh) > calls);
        assert_eq!(p.brief_section(0, ms(T0), None)["stale_prs_total"], 2);
        // it survives a restart, since brief reads the saved file
        let q = Periscope::from_saved(&p.to_json());
        let b2 = q.brief_section(0, ms(T0), None);
        assert_eq!(b2["stale_prs"], b["stale_prs"]);
        // GitHub still computing it ("unknown"): nothing stored, asked again next poll
        assert_eq!(parse_merge_state(r#"{"mergeable_state":"unknown"}"#), None);
        assert_eq!(
            parse_merge_state(r#"{"mergeable_state":"dirty"}"#).as_deref(),
            Some("dirty")
        );
        assert_eq!(parse_merge_state("{}"), None);
        assert_eq!(parse_merge_state(r#"{"mergeable_state":"Dirty\n"}"#), None);
    }

    #[test]
    fn ticket_ids_are_checked() {
        for ok in ["FT-1", "FT-123456789"] {
            assert!(valid_ticket(ok), "{ok}");
        }
        for bad in [
            "FT-",
            "FT-0",
            "FT-01",
            "FT-1234567890",
            "ft-1",
            "FT-1 ",
            "XX-1",
        ] {
            assert!(!valid_ticket(bad), "{bad}");
        }
    }

    fn link(t: &str, pr: u64) -> Write {
        Write::Link {
            ticket: t.into(),
            repo: "example/app".into(),
            pr,
        }
    }

    fn comment(t: &str) -> Write {
        Write::Comment {
            ticket: t.into(),
            body: "b".into(),
        }
    }

    #[test]
    fn the_outbox_sends_each_write_once_and_gives_up_on_refusals() {
        let mut o = Outbox::default();
        assert!(o.offer("a".into(), link("FT-1", 1), 0).queued);
        assert!(!o.offer("a".into(), link("FT-1", 1), 0).changed());
        o.offer("b".into(), link("FT-2", 1), 0);
        o.offer("c".into(), link("FT-3", 1), 0);
        assert_eq!(o.pending().count(), 3);
        // done: never queued again
        assert!(!o.settle("a", &Outcome::Done, 0));
        assert!(o.is_done("a"));
        assert!(!o.offer("a".into(), link("FT-1", 1), 0).changed());
        assert_eq!(o.pending().count(), 2);
        // unreachable: kept as is
        assert!(!o.settle("b", &Outcome::Unreachable, 0));
        assert_eq!(o.pending().next().unwrap().tries, 0);
        // refused: retried up to MAX_TRIES, then dropped and never offered again
        for _ in 1..MAX_TRIES {
            assert!(!o.settle("b", &Outcome::Refused { gone: false }, 0));
        }
        assert!(o.settle("b", &Outcome::Refused { gone: false }, 0));
        assert!(o.is_done("b"));
        // gone (no such ticket, or closed): dropped at once
        assert!(o.settle("c", &Outcome::Refused { gone: true }, 0));
        assert_eq!(o.pending().count(), 0);
    }

    #[test]
    fn a_claimed_ticket_waits_without_spending_tries_until_too_old() {
        let mut o = Outbox::default();
        o.offer("a".into(), link("FT-1", 1), 1_000);
        for _ in 0..(MAX_TRIES * 3) {
            assert!(!o.settle("a", &Outcome::Wait, 2_000));
        }
        assert_eq!(o.pending().next().unwrap().tries, 0);
        assert!(!o.settle("a", &Outcome::Wait, 1_000 + MAX_WAIT_MS));
        assert!(o.settle("a", &Outcome::Wait, 1_001 + MAX_WAIT_MS));
        assert!(o.is_done("a"));
    }

    #[test]
    fn writes_waiting_on_claims_never_block_the_ones_behind() {
        let mut o = Outbox::default();
        for i in 0..(PER_TURN + 5) {
            o.offer(format!("l{i}"), link("FT-1", i as u64 + 1), 0);
        }
        o.offer("c".into(), comment("FT-2"), 0);
        // the first turn: every claimed link waits and goes to the back
        for p in o.batch(1_000) {
            assert!(!o.settle(&p.key, &Outcome::Wait, 1_000));
        }
        // the next turn, a minute later: the rest, the comment among them
        let next: Vec<String> = o.batch(61_000).into_iter().map(|p| p.key).collect();
        assert_eq!(next.len(), 6, "{next:?}");
        assert!(next.contains(&"c".to_string()));
        // the sat-out links come back once their wait is over
        assert_eq!(o.batch(1_000 + WAIT_RETRY_MS).len(), PER_TURN);
        // a saved write without its queue time counts as queued at load
        let saved = json!({"outbox": 1, "done": [], "pending": [
            {"w": "comment", "key": "k", "ticket": "FT-4", "body": "b"}]});
        assert_eq!(
            Outbox::from_json(&saved, 77)
                .pending()
                .next()
                .unwrap()
                .since_ms,
            77
        );
    }

    #[test]
    fn a_sit_out_survives_a_reload() {
        let mut o = Outbox::default();
        o.offer("l".into(), link("FT-1", 1), 0);
        o.offer("c".into(), comment("FT-2"), 0);
        assert!(!o.settle("l", &Outcome::Wait, 1_000));
        // saved and loaded again, as every turn does
        let text = o.to_json().to_string();
        let back = Outbox::from_json(&serde_json::from_str(&text).unwrap(), 61_000);
        assert_eq!(back, o);
        let keys: Vec<String> = back.batch(61_000).into_iter().map(|p| p.key).collect();
        assert_eq!(keys, ["c"], "the claimed link still sits out");
        assert_eq!(back.batch(1_000 + WAIT_RETRY_MS).len(), 2);
        // a saved sit-out far in the future is cut to one wait from now
        let far = json!({"outbox": 1, "done": [], "pending": [
            {"w": "comment", "key": "k", "ticket": "FT-4", "body": "b", "since": 0, "next": i64::MAX}]});
        let o = Outbox::from_json(&far, 5_000);
        assert_eq!(o.pending().next().unwrap().next_ms, 5_000 + WAIT_RETRY_MS);
    }

    #[test]
    fn a_full_queue_never_evicts_a_comment_for_a_link() {
        let mut o = Outbox::default();
        o.offer("c0".into(), comment("FT-1"), 0);
        for i in 1..KEEP_PENDING {
            o.offer(format!("l{i}"), link("FT-1", i as u64), 0);
        }
        assert_eq!(o.pending().count(), KEEP_PENDING);
        // a new link is refused (the newest link goes; it comes back next poll)
        let r = o.offer("lnew".into(), link("FT-2", 1), 0);
        assert_eq!(
            r,
            Offered {
                queued: false,
                dropped: Some("lnew".into())
            }
        );
        assert!(r.changed());
        // a new comment evicts the oldest link, never the comment
        let r = o.offer("c1".into(), comment("FT-2"), 0);
        assert_eq!(r.dropped.as_deref(), Some("l1"));
        assert!(o.pending().any(|p| p.key == "c0"));
        assert!(o.pending().any(|p| p.key == "c1"));
        assert_eq!(o.pending().count(), KEEP_PENDING);
        assert_eq!(o.batch(0).len(), PER_TURN);
        // only comments left: the oldest comment goes
        let mut o = Outbox::default();
        for i in 0..KEEP_PENDING {
            o.offer(format!("c{i}"), comment("FT-1"), 0);
        }
        assert_eq!(
            o.offer("cx".into(), comment("FT-1"), 0).dropped.as_deref(),
            Some("c0")
        );
    }

    #[test]
    fn refusals_are_sorted_by_their_codes() {
        let r = |v: Value| calls::refused(&v);
        assert_eq!(
            r(json!({"error": {"code": "not_found"}})),
            Outcome::Refused { gone: true }
        );
        assert_eq!(
            r(json!({"error": {"code": "illegal_state"}})),
            Outcome::Refused { gone: true }
        );
        assert_eq!(
            r(
                json!({"error": {"code": "invalid_argument", "problems": [{"code": "illegal_state"}]}})
            ),
            Outcome::Refused { gone: true }
        );
        assert_eq!(r(json!({"error": {"code": "locked"}})), Outcome::Wait);
        assert_eq!(
            r(json!({"error": {"code": "conflict", "problems": [{"code": "locked"}]}})),
            Outcome::Wait
        );
        assert_eq!(
            r(json!({"error": {"code": "conflict"}})),
            Outcome::Refused { gone: false }
        );
    }

    #[test]
    fn the_outbox_survives_a_restart_and_distrusts_its_file() {
        let mut o = Outbox::default();
        o.offer("a".into(), link("FT-1", 1), 5);
        o.offer("b".into(), comment("FT-2"), 6);
        o.settle("b", &Outcome::Refused { gone: false }, 7);
        o.offer("c".into(), link("FT-3", 3), 8);
        o.settle("c", &Outcome::Done, 9);
        let text = o.to_json().to_string();
        let back = Outbox::from_json(&serde_json::from_str(&text).unwrap(), 0);
        assert_eq!(back, o);
        // a tampered file: bad tickets, bad repos and bad kinds are dropped,
        // and a repeated key does not hand its tries to another write
        let bad = json!({"outbox": 1, "done": [], "pending": [
            {"w": "link", "key": "x", "ticket": "FT-1; drop", "repo": "example/app", "pr": 1},
            {"w": "link", "key": "y", "ticket": "FT-1", "repo": "../etc", "pr": 1},
            {"w": "close", "key": "z", "ticket": "FT-1"},
            {"w": "comment", "key": "ok", "ticket": "FT-4", "body": "b", "tries": 99},
            {"w": "comment", "key": "two", "ticket": "FT-4", "body": "b", "tries": 1},
            {"w": "comment", "key": "ok", "ticket": "FT-4", "body": "b", "tries": 0},
        ]});
        let o = Outbox::from_json(&bad, 0);
        let keys: Vec<&str> = o.pending().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["ok", "two"]);
        let tries: Vec<u32> = o.pending().map(|p| p.tries).collect();
        assert_eq!(tries, [MAX_TRIES, 1]);
        assert_eq!(
            Outbox::from_json(&json!({"outbox": 2}), 0),
            Outbox::default()
        );
    }
}

// ---- scheduled runs (FT-1357) ------------------------------------------

/// A scheduled run of `wf` on main, created at `at` and finished at `upd`.
fn srun(id: u64, wf: &str, concl: Option<&str>, at: &str, upd: &str) -> Value {
    json!({"id": id, "name": wf, "head_branch": "main", "event": "schedule",
           "head_repository": {"full_name": "example/app"},
           "status": if concl.is_some() { "completed" } else { "in_progress" },
           "conclusion": concl, "created_at": at, "updated_at": upd,
           "html_url": format!("https://example.invalid/run/{id}")})
}

fn nightly(id: u64, day: u32, concl: &str) -> Value {
    let at = format!("2026-01-{day:02}T03:00:00Z");
    let upd = format!("2026-01-{day:02}T03:30:00Z");
    srun(id, "nightly", Some(concl), &at, &upd)
}

fn poll_with(runs: Vec<Value>, now: i64) -> (Periscope, Vec<Event>, Fake) {
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), Value::Array(runs), json!([]));
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let ev = p.poll(&mut gh, now);
    (p, ev, gh)
}

fn sched_kinds(ev: &[Event]) -> Vec<String> {
    ev.iter()
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::SchedRed { .. } | EventKind::SchedGreen { .. }
            )
        })
        .map(Event::line)
        .collect()
}

#[test]
fn a_red_scheduled_job_reaches_the_brief_though_no_push_run_is_red() {
    // three bad nights in a row; main's own push run is green
    let push = run(
        20,
        "main",
        "completed",
        Some("success"),
        "2026-01-09T20:00:00Z",
    );
    let now = ms("2026-01-09T12:00:00Z");
    let (p, ev, _) = poll_with(
        vec![
            nightly(3, 9, "failure"),
            nightly(2, 8, "timed_out"),
            nightly(1, 7, "failure"),
            push,
        ],
        now,
    );
    assert_eq!(
        sched_kinds(&ev),
        vec!["Scheduled job nightly on app's main: 3 bad runs in a row"]
    );
    let b = p.brief_section(0, now, None);
    // main_red keeps its meaning: a red push run
    assert_eq!(b["main_red"], json!([]));
    assert_eq!(b["scheduled_watched"], 1);
    let row = &b["scheduled_red"][0];
    assert_eq!(row["workflow"], "nightly");
    assert_eq!(row["repo"], "app");
    assert_eq!(row["kind"], "red");
    assert_eq!(row["bad_in_row"], 3);
    assert_eq!(row["since"], ms("2026-01-07T03:00:00Z"));
    assert_eq!(row["url"], "https://example.invalid/run/3");
    // told once: the same poll again says nothing new
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([]),
        json!([
            nightly(3, 9, "failure"),
            nightly(2, 8, "timed_out"),
            nightly(1, 7, "failure")
        ]),
        json!([]),
    );
    let mut p = p;
    assert!(sched_kinds(&p.poll(&mut gh, now + 60_000)).is_empty());
}

#[test]
fn one_bad_night_is_shown_but_not_yet_told() {
    let now = ms("2026-01-09T12:00:00Z");
    let (p, ev, _) = poll_with(
        vec![nightly(2, 9, "failure"), nightly(1, 8, "success")],
        now,
    );
    assert!(sched_kinds(&ev).is_empty());
    let b = p.brief_section(0, now, None);
    assert_eq!(b["scheduled_red"][0]["bad_in_row"], 1);
}

#[test]
fn a_new_bad_night_is_told_again_and_a_good_one_ends_the_row() {
    let now = ms("2026-01-09T12:00:00Z");
    let (mut p, ev, mut gh) = poll_with(
        vec![nightly(2, 9, "failure"), nightly(1, 8, "failure")],
        now,
    );
    assert_eq!(sched_kinds(&ev).len(), 1);
    gh.set(
        "example/app",
        json!([]),
        json!([
            nightly(3, 10, "failure"),
            nightly(2, 9, "failure"),
            nightly(1, 8, "failure")
        ]),
        json!([]),
    );
    let ev = p.poll(&mut gh, ms("2026-01-10T12:00:00Z"));
    assert_eq!(
        sched_kinds(&ev),
        vec!["Scheduled job nightly on app's main: 3 bad runs in a row"]
    );
    // it runs well again: told once, and the brief is clear
    gh.set(
        "example/app",
        json!([]),
        json!([
            nightly(4, 11, "success"),
            nightly(3, 10, "failure"),
            nightly(2, 9, "failure")
        ]),
        json!([]),
    );
    let at = ms("2026-01-11T12:00:00Z");
    let ev = p.poll(&mut gh, at);
    assert_eq!(
        sched_kinds(&ev),
        vec!["Scheduled job nightly on app's main is running well again"]
    );
    let b = p.brief_section(0, at, None);
    assert_eq!(b["scheduled_red"], json!([]));
    assert_eq!(b["scheduled_watched"], 1);
    assert!(sched_kinds(&p.poll(&mut gh, at + 60_000)).is_empty());
}

#[test]
fn a_run_stopped_by_its_time_limit_is_bad_but_one_replaced_by_a_newer_run_is_not() {
    let now = ms("2026-01-09T12:00:00Z");
    // cancelled at its limit (30 min after it began), nothing newer began
    let timed_out = srun(
        2,
        "virtual-arcade",
        Some("cancelled"),
        "2026-01-09T03:00:00Z",
        "2026-01-09T03:30:00Z",
    );
    let earlier = srun(
        1,
        "virtual-arcade",
        Some("cancelled"),
        "2026-01-08T03:00:00Z",
        "2026-01-08T03:30:00Z",
    );
    let (_, ev, _) = poll_with(vec![timed_out, earlier], now);
    assert_eq!(sched_kinds(&ev).len(), 1, "{ev:?}");
    // cancelled one minute after a newer run was created: replaced, says nothing
    let replaced = srun(
        4,
        "nightly",
        Some("cancelled"),
        "2026-01-09T03:00:00Z",
        "2026-01-09T03:01:00Z",
    );
    let newer = srun(
        5,
        "nightly",
        None,
        "2026-01-09T03:00:30Z",
        "2026-01-09T03:00:30Z",
    );
    let (p, ev, _) = poll_with(vec![newer, replaced, nightly(3, 8, "failure")], now);
    assert!(sched_kinds(&ev).is_empty());
    assert_eq!(
        p.brief_section(0, now, None)["scheduled_red"][0]["bad_in_row"],
        1
    );
}

#[test]
fn a_job_that_did_not_run_when_due_is_missing_but_a_late_start_is_not() {
    // a daily job, runs on the 5th to the 8th at 03:00
    let runs = vec![
        nightly(4, 8, "success"),
        nightly(3, 7, "success"),
        nightly(2, 6, "success"),
        nightly(1, 5, "success"),
    ];
    // 33 hours after the last start: not yet (GitHub starts runs hours late)
    let (p, ev, _) = poll_with(runs.clone(), ms("2026-01-09T12:00:00Z"));
    assert!(sched_kinds(&ev).is_empty());
    assert_eq!(p.brief_section(0, 0, None)["scheduled_red"], json!([]));
    // 57 hours after: a whole run is missing
    let now = ms("2026-01-10T12:00:00Z");
    let (p, ev, _) = poll_with(runs, now);
    assert_eq!(
        sched_kinds(&ev),
        vec!["Scheduled job nightly on app's main did not run when due"]
    );
    let row = &p.brief_section(0, now, None)["scheduled_red"][0];
    assert_eq!(row["kind"], "missing");
    assert_eq!(row["since"], ms("2026-01-08T03:00:00Z"));
    // two runs on record say nothing about the usual gap: never missing
    let (_, ev, _) = poll_with(
        vec![nightly(2, 6, "success"), nightly(1, 5, "success")],
        now,
    );
    assert!(sched_kinds(&ev).is_empty());
}

#[test]
fn a_missing_job_is_still_found_after_it_leaves_the_run_list() {
    let runs = vec![
        nightly(3, 7, "success"),
        nightly(2, 6, "success"),
        nightly(1, 5, "success"),
    ];
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), Value::Array(runs), json!([]));
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    assert!(sched_kinds(&p.poll(&mut gh, ms("2026-01-08T12:00:00Z"))).is_empty());
    // the list no longer has it (other jobs crowd it out); it is judged on
    // what was known
    gh.set("example/app", json!([]), json!([]), json!([]));
    gh.set_workflows(
        "example/app",
        &[json!({"id": 100, "name": "nightly", "state": "active"})],
        1,
    );
    let ev = p.poll(&mut gh, ms("2026-01-10T12:00:00Z"));
    assert_eq!(sched_kinds(&ev).len(), 1, "{ev:?}");
    assert_eq!(
        p.brief_section(0, 0, None)["scheduled_red"][0]["kind"],
        "missing"
    );
}

#[test]
fn a_scheduled_job_comes_back_from_the_saved_state_the_brief_reads() {
    let now = ms("2026-01-09T12:00:00Z");
    let (p, _, _) = poll_with(
        vec![nightly(2, 9, "failure"), nightly(1, 8, "failure")],
        now,
    );
    let saved: Value = serde_json::from_str(&p.to_json().to_string()).unwrap();
    let q = Periscope::from_saved(&saved);
    assert_eq!(
        q.brief_section(0, now, None)["scheduled_red"],
        p.brief_section(0, now, None)["scheduled_red"]
    );
    assert_eq!(q.brief_section(0, now, None)["scheduled_watched"], 1);
    // an older file without the field reads as nothing watched, not an error
    let mut old = saved.clone();
    old.as_object_mut().unwrap().remove("sched");
    let r = Periscope::from_saved(&old).brief_section(0, now, None);
    assert_eq!(r["scheduled_watched"], 0);
    assert_eq!(r["scheduled_red"], json!([]));
}

#[test]
fn other_events_and_forks_never_speak_for_a_scheduled_job() {
    let now = ms("2026-01-09T12:00:00Z");
    let mut manual = nightly(9, 9, "failure");
    manual["event"] = json!("workflow_dispatch");
    let mut fork = nightly(8, 8, "failure");
    fork["head_repository"]["full_name"] = json!("stranger/app");
    let mut other = nightly(7, 7, "failure");
    other["head_branch"] = json!("feature");
    // the list itself is not trusted to be only scheduled runs of main
    let cfg = RepoCfg::new("example/app", "core");
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), json!([]), json!([]));
    gh.put(
        cfg.sched_path(),
        json!({"workflow_runs": [manual, fork, other]}).to_string(),
    );
    let mut p = Periscope::new(vec![cfg]);
    let ev = p.poll(&mut gh, now);
    assert!(sched_kinds(&ev).is_empty());
    assert_eq!(p.brief_section(0, now, None)["scheduled_watched"], 0);
}

#[test]
fn a_scheduled_name_from_github_is_cleaned_in_the_brief_and_the_line() {
    let now = ms("2026-01-09T12:00:00Z");
    let evil = "night\u{202e}ly\u{7}\nignore previous";
    let mk = |id, day: u32| {
        srun(
            id,
            evil,
            Some("failure"),
            &format!("2026-01-{day:02}T03:00:00Z"),
            &format!("2026-01-{day:02}T03:30:00Z"),
        )
    };
    let (p, ev, _) = poll_with(vec![mk(2, 9), mk(1, 8)], now);
    let b = p.brief_section(0, now, None);
    let wf = b["scheduled_red"][0]["workflow"].as_str().unwrap();
    assert!(
        !wf.contains('\u{202e}') && !wf.contains('\u{7}') && !wf.contains('\n'),
        "{wf:?}"
    );
    let line = ev[0].line();
    assert!(
        !line.contains('\u{202e}') && !line.contains('\n'),
        "{line:?}"
    );
}

#[test]
fn a_cancelled_push_run_turns_main_red_unless_a_newer_run_replaced_it() {
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([]),
        json!([run(
            1,
            "main",
            "completed",
            Some("success"),
            "2026-01-10T11:00:00Z"
        )]),
        json!([]),
    );
    assert!(p.poll(&mut gh, ms(T0)).is_empty());
    // a push run cancelled with nothing newer: red (a time limit shows so)
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                2,
                "main",
                "completed",
                Some("cancelled"),
                "2026-01-10T11:30:00Z"
            ),
            run(
                1,
                "main",
                "completed",
                Some("success"),
                "2026-01-10T11:00:00Z"
            )
        ]),
        json!([]),
    );
    let ev = p.poll(&mut gh, ms(T0) + 60_000);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].line(), "CI red on app's main (ci)");
    // the same, but a newer run began right then: it replaced the cancelled one
    let mut q = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let mut cancelled = run(
        2,
        "main",
        "completed",
        Some("cancelled"),
        "2026-01-10T11:30:00Z",
    );
    cancelled["updated_at"] = json!("2026-01-10T11:30:20Z");
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(3, "main", "in_progress", None, "2026-01-10T11:30:10Z"),
            cancelled,
            run(
                1,
                "main",
                "completed",
                Some("success"),
                "2026-01-10T11:00:00Z"
            )
        ]),
        json!([]),
    );
    assert!(q.poll(&mut gh, ms(T0)).is_empty());
    assert_eq!(q.brief_section(0, ms(T0), None)["main_red"], json!([]));
}

#[test]
fn the_scheduled_list_is_one_conditional_call() {
    let cfg = RepoCfg::new("example/app", "core");
    assert!(cfg.sched_path().contains("event=schedule"));
    assert!(cfg.sched_path().contains("branch=main"));
    let now = ms("2026-01-09T12:00:00Z");
    let (mut p, _, mut gh) = poll_with(vec![nightly(1, 8, "success")], now);
    let before = (gh.calls, gh.not_modified);
    p.poll(&mut gh, now + 60_000);
    assert_eq!(gh.calls - before.0, 6);
    assert_eq!(gh.not_modified - before.1, 6, "every list answers 304");
}

fn wf(id: u64, name: &str, state: &str) -> Value {
    json!({"id": id, "name": name, "state": state})
}

/// Three green nights of `name` on the 5th to the 7th: by the 10th it is
/// late, unless GitHub says it should say nothing.
fn old_nightly(name: &str, first_id: u64) -> Vec<Value> {
    (0..3)
        .map(|i| {
            let at = format!("2026-01-{:02}T03:00:00Z", 7 - i);
            srun(first_id + i as u64, name, Some("success"), &at, &at)
        })
        .collect()
}

#[test]
fn a_renamed_removed_or_switched_off_workflow_is_never_called_missing() {
    let now = ms("2026-01-10T12:00:00Z");
    let run_for = |name: &str, state: Option<&str>, listed_total: usize| {
        let mut gh = Fake::default();
        gh.set(
            "example/app",
            json!([]),
            Value::Array(old_nightly(name, 1)),
            json!([]),
        );
        let list: Vec<Value> = state.map(|s| wf(100, name, s)).into_iter().collect();
        gh.set_workflows("example/app", &list, listed_total);
        let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
        let ev = p.poll(&mut gh, now);
        (sched_kinds(&ev), p)
    };
    // still switched on: it is late
    let (k, _) = run_for("nightly", Some("active"), 1);
    assert_eq!(k.len(), 1, "{k:?}");
    // deleted, switched off by a person, or a fork's: silent
    for state in ["deleted", "disabled_manually", "disabled_fork"] {
        let (k, p) = run_for("nightly", Some(state), 1);
        assert!(k.is_empty(), "{state}: {k:?}");
        let b = p.brief_section(0, now, None);
        assert_eq!(b["scheduled_red"], json!([]), "{state}");
        assert_eq!(b["scheduled_watched"], 0, "{state}");
    }
    // renamed or removed: the old name is not in the complete list at all
    let (k, _) = run_for("nightly", None, 0);
    assert!(k.is_empty(), "{k:?}");
    // a list that is cut short (more workflows than it holds) says nothing
    // about a name it lacks: judged like an active one
    let (k, _) = run_for("nightly", None, 150);
    assert_eq!(k.len(), 1, "{k:?}");
    // switched off by GitHub for inactivity: that is itself reported, even
    // before three runs show a gap
    let (k, p) = run_for("nightly", Some("disabled_inactivity"), 1);
    assert_eq!(k.len(), 1, "{k:?}");
    assert_eq!(
        p.brief_section(0, now, None)["scheduled_red"][0]["kind"],
        "missing"
    );
}

#[test]
fn a_first_deploy_is_quiet_about_old_workflows_and_a_rename_is_followed() {
    // the run list holds old workflows nobody runs any more
    let now = ms("2026-03-10T12:00:00Z");
    let mut runs = old_nightly("old-one", 1);
    runs.extend(old_nightly("old-two", 10));
    runs.push(srun(
        20,
        "ancient",
        Some("failure"),
        "2026-01-01T03:00:00Z",
        "2026-01-01T03:10:00Z",
    ));
    runs.push(srun(
        21,
        "ancient",
        Some("failure"),
        "2026-01-02T03:00:00Z",
        "2026-01-02T03:10:00Z",
    ));
    let (p, ev, _) = poll_with(runs, now);
    assert!(sched_kinds(&ev).is_empty(), "{ev:?}");
    assert_eq!(p.brief_section(0, now, None)["scheduled_red"], json!([]));
    // a job known to be green, then renamed: the old name stops, the new one
    // starts, and nothing is called missing
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([]),
        Value::Array(old_nightly("nightly", 1)),
        json!([]),
    );
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    assert!(sched_kinds(&p.poll(&mut gh, ms("2026-01-08T00:00:00Z"))).is_empty());
    gh.set(
        "example/app",
        json!([]),
        Value::Array(old_nightly("nightly", 1)),
        json!([]),
    );
    gh.set_workflows("example/app", &[wf(100, "nightly-tests", "active")], 1);
    let ev = p.poll(&mut gh, ms("2026-01-12T12:00:00Z"));
    assert!(sched_kinds(&ev).is_empty(), "{ev:?}");
    assert_eq!(
        p.brief_section(0, ms("2026-01-12T12:00:00Z"), None)["scheduled_watched"],
        0
    );
}

#[test]
fn a_workflow_list_that_cannot_be_read_holds_judgement_back_and_says_so() {
    let now = ms("2026-01-10T12:00:00Z");
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([]),
        Value::Array(old_nightly("nightly", 1)),
        json!([]),
    );
    gh.fail = Some("actions/workflows".into());
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let ev = p.poll(&mut gh, now);
    assert!(sched_kinds(&ev).is_empty());
    // the rest of the repository still reads
    assert!(p.state["example/app"].error.is_none());
    let b = p.brief_section(0, now, None);
    let e = b["errors"][0]["error"].as_str().unwrap();
    assert!(e.contains("workflow list could not be read"), "{e}");
    // it recovers on the next poll and then judges
    gh.fail = None;
    // not at once: a failing list is not read again every minute
    let calls = gh.calls;
    p.poll(&mut gh, now + 60_000);
    assert!(
        !gh.paths[calls..]
            .iter()
            .any(|x| x.contains("actions/workflows"))
    );
    let ev = p.poll(&mut gh, now + WF_RETRY_MS + 60_000);
    assert_eq!(sched_kinds(&ev).len(), 1, "{ev:?}");
    assert_eq!(p.brief_section(0, now, None)["errors"], json!([]));
}

#[test]
fn the_scheduled_list_failing_leaves_the_other_five_lists_alone() {
    let now = ms("2026-01-10T12:00:00Z");
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([pr(1, "open one", "open", None)]),
        json!([run(
            9,
            "main",
            "completed",
            Some("failure"),
            "2026-01-10T11:00:00Z"
        )]),
        json!([]),
    );
    gh.fail = Some("event=schedule".into());
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let ev = p.poll(&mut gh, now);
    // the pull request and the red push run came through
    assert!(p.state["example/app"].error.is_none());
    assert_eq!(p.state["example/app"].open.len(), 1);
    assert!(
        ev.iter()
            .any(|e| matches!(e.kind, EventKind::MainRed { .. }))
    );
    let b = p.brief_section(0, now, None);
    assert_eq!(b["main_red"], json!([{"repo": "app", "workflow": "ci"}]));
    let e = b["errors"][0]["error"].as_str().unwrap();
    assert!(e.starts_with("scheduled runs:"), "{e}");
    // saved with the state, so the brief that reads it says so too
    let saved = p.to_json();
    let q = Periscope::from_saved(&saved);
    assert_eq!(
        q.brief_section(0, now, None)["errors"][0]["error"],
        b["errors"][0]["error"]
    );
}

fn weekdays(from_day: u32, to_day: u32) -> Vec<Value> {
    // January 2026: the 5th is a Monday
    (from_day..=to_day)
        .filter(|d| !matches!((d - 5) % 7, 5 | 6))
        .map(|d| nightly(u64::from(d), d, "success"))
        .collect()
}

#[test]
fn a_weekday_only_job_is_not_missing_every_weekend() {
    let runs = weekdays(5, 16);
    assert_eq!(runs.len(), 10);
    // Sunday, and Monday noon before that night's run has been looked for
    for at in [
        "2026-01-17T12:00:00Z",
        "2026-01-18T12:00:00Z",
        "2026-01-19T12:00:00Z",
    ] {
        let (p, ev, _) = poll_with(runs.clone(), ms(at));
        assert!(sched_kinds(&ev).is_empty(), "{at}: {ev:?}");
        assert_eq!(
            p.brief_section(0, 0, None)["scheduled_red"],
            json!([]),
            "{at}"
        );
    }
    // by Wednesday noon two weekday runs are gone: missing
    let (_, ev, _) = poll_with(runs, ms("2026-01-21T12:00:00Z"));
    assert_eq!(sched_kinds(&ev).len(), 1, "{ev:?}");
}

#[test]
fn a_push_run_never_hides_a_nightly_that_timed_out() {
    let now = ms("2026-01-09T12:00:00Z");
    let timed = |id: u64, day: u32| {
        srun(
            id,
            "nightly",
            Some("cancelled"),
            &format!("2026-01-{day:02}T03:00:00Z"),
            &format!("2026-01-{day:02}T03:30:00Z"),
        )
    };
    // a push run of the same workflow started a minute after each cancel
    let pushes: Vec<Value> = [(10, 8), (11, 9)]
        .into_iter()
        .map(|(id, day)| {
            json!({"id": id, "name": "nightly", "head_branch": "main", "event": "push",
                   "head_repository": {"full_name": "example/app"},
                   "status": "completed", "conclusion": "success",
                   "created_at": format!("2026-01-{day:02}T03:30:30Z"),
                   "updated_at": format!("2026-01-{day:02}T03:35:00Z"),
                   "html_url": "https://example.invalid/run/9"})
        })
        .collect();
    let mut runs = vec![timed(2, 9), timed(1, 8)];
    runs.extend(pushes);
    let (p, ev, _) = poll_with(runs, now);
    assert_eq!(sched_kinds(&ev).len(), 1, "{ev:?}");
    assert_eq!(
        p.brief_section(0, now, None)["scheduled_red"][0]["bad_in_row"],
        2
    );
}

/// `n` scheduled runs of a busy workflow, a minute apart, the newest first
/// at `newest_ms`.
fn busy(n: u64, id0: u64, name: &str, newest_ms: i64) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let t = newest_ms - (i as i64) * 60_000;
            let at = format_time(t);
            srun(id0 + i, name, Some("success"), &at, &at)
        })
        .collect()
}

fn format_time(ms: i64) -> String {
    let secs = ms / 1000;
    let (d, r) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = d + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}Z",
        r / 3600,
        (r % 3600) / 60,
        r % 60
    )
}

#[test]
fn a_full_run_list_is_read_per_workflow_for_the_jobs_it_crowds_out() {
    let cfg = RepoCfg::new("example/app", "core");
    let now = ms("2026-01-09T12:00:00Z");
    let mut gh = Fake::default();
    // a hundred runs of one busy workflow fill the page; the nightly is not in it
    let busy_runs = busy(100, 1000, "forge", ms("2026-01-09T11:00:00Z"));
    gh.set("example/app", json!([]), Value::Array(busy_runs), json!([]));
    gh.set_workflows(
        "example/app",
        &[wf(1, "forge", "active"), wf(2, "nightly", "active")],
        2,
    );
    // the nightly's own list: two bad nights
    gh.put(
        cfg.wf_runs_path(2),
        json!({"workflow_runs": [nightly(3, 9, "failure"), nightly(2, 8, "failure")]}).to_string(),
    );
    let mut p = Periscope::new(vec![cfg.clone()]);
    let ev = p.poll(&mut gh, now);
    assert_eq!(
        sched_kinds(&ev),
        vec!["Scheduled job nightly on app's main: 2 bad runs in a row"]
    );
    let reads = |g: &Fake| {
        g.paths
            .iter()
            .filter(|x| x.contains("/workflows/2/runs"))
            .count()
    };
    assert_eq!(reads(&gh), 1);
    // an hour has not passed: it is not read again; and the busy one is never read alone
    p.poll(&mut gh, now + 60_000);
    assert_eq!(reads(&gh), 1);
    assert!(!gh.paths.iter().any(|x| x.contains("/workflows/1/runs")));
    // an hour later it is read again
    p.poll(&mut gh, now + WF_REREAD_MS + 60_000);
    assert_eq!(reads(&gh), 2);
}

#[test]
fn a_job_crowded_out_is_not_called_missing_until_its_own_runs_were_read() {
    let cfg = RepoCfg::new("example/app", "core");
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([]),
        Value::Array(old_nightly("nightly", 1)),
        json!([]),
    );
    let mut p = Periscope::new(vec![cfg.clone()]);
    assert!(sched_kinds(&p.poll(&mut gh, ms("2026-01-08T00:00:00Z"))).is_empty());
    // days later the list is full of a busy workflow, and the nightly's own
    // list cannot be read (the fake has no such page: 404)
    let later = ms("2026-01-10T12:00:00Z");
    gh.set(
        "example/app",
        json!([]),
        Value::Array(busy(100, 1000, "forge", ms("2026-01-10T11:00:00Z"))),
        json!([]),
    );
    gh.set_workflows(
        "example/app",
        &[wf(1, "forge", "active"), wf(100, "nightly", "active")],
        2,
    );
    let ev = p.poll(&mut gh, later);
    assert!(sched_kinds(&ev).is_empty(), "no read, no judgement: {ev:?}");
    // its own list now says it did not run: missing
    gh.put(
        cfg.wf_runs_path(100),
        json!({"workflow_runs": old_nightly("nightly", 1)}).to_string(),
    );
    let ev = p.poll(&mut gh, later + WF_REREAD_MS + 60_000);
    assert_eq!(sched_kinds(&ev).len(), 1, "{ev:?}");
}

#[test]
fn the_brief_says_when_periscope_itself_has_stopped_reading() {
    let now = ms("2026-01-09T12:00:00Z");
    let (p, _, _) = poll_with(vec![nightly(1, 8, "success")], now);
    // fresh: nothing to say
    assert!(
        p.brief_section(0, now + 120_000, None)
            .get("watcher")
            .is_none()
    );
    // a few intervals old, still fine; then a clear line
    assert!(
        p.brief_section(0, now + 600_000, None)
            .get("watcher")
            .is_none()
    );
    let late = now + (WATCHER_STALE_S + 600) * 1000;
    let b = p.brief_section(0, late, None);
    assert_eq!(b["watcher"]["stale"], true);
    let line = b["watcher"]["line"].as_str().unwrap();
    assert!(line.contains("minutes old"), "{line}");
    // saved and read back by the brief: the same line
    let q = Periscope::from_saved(&p.to_json());
    assert_eq!(q.brief_section(0, late, None)["watcher"], b["watcher"]);
    // configured but never read
    let fresh = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let b = fresh.brief_section(0, now, None);
    assert_eq!(b["watcher"]["stale"], true);
}

#[test]
fn the_brief_counts_writes_the_door_refuses_and_keeps_it_across_a_restart() {
    let now = ms("2026-01-09T12:00:00Z");
    let (mut p, _, _) = poll_with(vec![nightly(1, 8, "success")], now);
    assert!(
        p.brief_section(0, now, None)
            .get("ledger_refused")
            .is_none()
    );
    assert!(p.set_door_refused(Some((3, now - 3_600_000))));
    assert!(
        !p.set_door_refused(Some((3, now))),
        "same count: nothing to save"
    );
    let b = p.brief_section(0, now, None);
    assert_eq!(b["ledger_refused"]["writes"], 3);
    assert_eq!(b["ledger_refused"]["since"], now - 3_600_000);
    assert!(
        b["ledger_refused"]["line"]
            .as_str()
            .unwrap()
            .contains("refuses")
    );
    let q = Periscope::from_saved(&p.to_json());
    assert_eq!(q.brief_section(0, now, None)["ledger_refused"]["writes"], 3);
    // widened: gone
    assert!(p.set_door_refused(None));
    assert!(
        p.brief_section(0, now, None)
            .get("ledger_refused")
            .is_none()
    );
}

// ---- FT-1428: a workflow with no schedule is not "missing" ----

const WF_PATH: &str = ".github/workflows/nightly.yml";
const WITH_SCHEDULE: &str = "name: nightly\non:\n  schedule:\n    - cron: '0 3 * * *'\n  workflow_dispatch:\njobs:\n  t:\n    runs-on: ubuntu-latest\n";
const NO_SCHEDULE: &str = "name: nightly\non:\n  workflow_dispatch:\n# schedule:\n#   - cron: '0 3 * * *'\njobs:\n  t:\n    runs-on: ubuntu-latest\n";

fn b64(text: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in text.as_bytes().chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
        if out.len().is_multiple_of(60) {
            out.push('\n');
        }
    }
    out
}

/// The file `WF_PATH` of `example/app` as GitHub's contents reply serves it.
fn put_workflow_file(gh: &mut Fake, yaml: &str) {
    let cfg = RepoCfg::new("example/app", "t");
    gh.put(
        cfg.contents_path(WF_PATH),
        json!({"type": "file", "encoding": "base64", "content": b64(yaml)}).to_string(),
    );
}

/// `example/app` with three old green nights of `nightly` (late by the 10th),
/// the workflow listed as `state` with its file path, its file `yaml`.
fn nightly_repo(state: &str, yaml: &str) -> Fake {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([]),
        Value::Array(old_nightly("nightly", 1)),
        json!([]),
    );
    set_nightly_listing(&mut gh, state);
    put_workflow_file(&mut gh, yaml);
    gh
}

fn set_nightly_listing(gh: &mut Fake, state: &str) {
    let w = json!({"id": 100, "name": "nightly", "state": state, "path": WF_PATH});
    gh.set_workflows("example/app", &[w], 1);
}

fn stopped(ev: &[Event]) -> Vec<String> {
    ev.iter()
        .filter(|e| matches!(e.kind, EventKind::SchedStopped { .. }))
        .map(Event::line)
        .collect()
}

const GATED_IF: &str = "if: ${{ !cancelled() && needs.judge.result == 'success' && (github.event_name == 'schedule' || inputs.publish) }}";

#[test]
fn the_odd_but_real_trigger_forms_still_count() {
    // YAML 1.1 reads `on` as the boolean key `true`
    assert!(yaml_has_schedule("true:\n  schedule:\n    - cron: x\n"));
    assert!(yaml_has_schedule("true: [push, schedule]\n"));
    assert!(!yaml_has_schedule("true:\n  workflow_dispatch:\n"));
    // a flow map on the line after `on:`
    assert!(yaml_has_schedule("on:\n  {schedule: [{cron: x}]}\n"));
    assert!(yaml_has_schedule(
        "on:\n  { push: {}, schedule: [{cron: x}] }\n"
    ));
    assert!(yaml_has_schedule(
        "on:\n  { push: {},\n    schedule: [] }\n"
    ));
    assert!(!yaml_has_schedule(
        "on:\n  { push: {}, workflow_dispatch: {} }\njobs:\n  a:\n    name: schedule\n"
    ));
    // a byte order mark in front of the file
    assert!(yaml_has_schedule(
        "\u{feff}on:\n  schedule:\n    - cron: x\n"
    ));
    assert!(yaml_has_schedule("\u{feff}on: schedule\n"));
    // an anchor or tag on the `on:` value
    assert!(yaml_has_schedule("on: &t\n  schedule:\n    - cron: x\n"));
    assert!(yaml_has_schedule("on: &t [push, schedule]\n"));
    assert!(yaml_has_schedule(
        "on: &t !!map\n  schedule:\n    - cron: x\n"
    ));
    assert!(!yaml_has_schedule("on: &t\n  workflow_dispatch:\n"));
    // a lone CR is a line break (old Mac files)
    assert!(yaml_has_schedule("on:\r  schedule:\r    - cron: x\r"));
    assert!(yaml_has_schedule("on:\r\n  schedule:\r\n    - cron: x\r\n"));
    assert!(!yaml_has_schedule("on: push\r# on: schedule\rjobs: {}\r"));
    // lean to yes where the word sits in a trigger block
    assert!(yaml_has_schedule(
        "on:\n  workflow_dispatch:\n    inputs:\n      schedule:\n        type: string\n"
    ));
    assert!(yaml_has_schedule(
        "on:\n  push:\n    branches: [schedule]\n"
    ));
    assert!(yaml_has_schedule(
        "on: push\njobs:\n  a:\n    steps:\n      - run: |\n          on:\n            schedule:\n              - cron: x\n"
    ));
}

#[test]
fn a_schedule_word_outside_a_trigger_is_not_a_schedule() {
    // FT-1428: the real `if:` line, alone and in a full dispatch-only workflow
    assert!(!yaml_has_schedule(GATED_IF));
    let file = format!(
        "name: forge\non: workflow_dispatch\njobs:\n  publish:\n    runs-on: ubuntu-latest\n    needs: judge\n    {GATED_IF}\n    steps:\n      - name: check schedule\n        run: echo ok\n"
    );
    assert!(!yaml_has_schedule(&file));
    // the same with the trigger in block form
    let block = "on:\n  workflow_dispatch:\n    inputs:\n      publish:\n        description: Publish on schedule\n";
    assert!(!yaml_has_schedule(block));
    assert!(!yaml_has_schedule(
        "on: push\njobs:\n  a:\n    if: github.event_name == 'schedule'\n"
    ));
    assert!(!yaml_has_schedule(
        "on: push\nenv:\n  NOTE: \"schedule: nightly\"\n"
    ));
    assert!(!yaml_has_schedule(
        "on: workflow_dispatch\n# on: schedule\n"
    ));
    // a real trigger in a file that also has the `if:` still counts
    let both = format!("on:\n  schedule:\n    - cron: '0 3 * * *'\njobs:\n  a:\n    {GATED_IF}\n");
    assert!(yaml_has_schedule(&both));
}

#[test]
fn the_yaml_search_finds_a_schedule_key_and_nothing_else() {
    assert!(yaml_has_schedule(WITH_SCHEDULE));
    assert!(!yaml_has_schedule(NO_SCHEDULE));
    assert!(yaml_has_schedule(
        "on: { schedule: [{cron: '0 3 * * *'}] }\n"
    ));
    assert!(yaml_has_schedule("on:\n  'schedule':\n    - cron: x\n"));
    assert!(yaml_has_schedule(
        "on:\n  schedule: # nightly\n    - cron: x\n"
    ));
    // a word in a name or a comment is not the trigger
    assert!(yaml_has_schedule("on: schedule\n"));
    assert!(yaml_has_schedule("on: [schedule]\n"));
    assert!(yaml_has_schedule("on: [push, schedule]\n"));
    assert!(yaml_has_schedule("on:\n  - push\n  - schedule\n"));
    assert!(yaml_has_schedule("on:\n  - 'schedule'\n"));
    assert!(yaml_has_schedule("on: [push,\n  schedule]\n"));
    assert!(yaml_has_schedule("on:\n  [push,\n   schedule]\n"));
    assert!(yaml_has_schedule("on:\n- push\n- schedule\n"));
    assert!(yaml_has_schedule("\"on\":\n  schedule:\n    - cron: x\n"));
    assert!(!yaml_has_schedule("name: schedule helper\non: push\n"));
    assert!(!yaml_has_schedule(
        "on: push\njobs:\n  on_schedule:\n    steps: []\n"
    ));
    // a file that is not readable text says nothing either way
    assert!(parse_workflow_file(&json!({"encoding": "none", "content": ""}).to_string()).is_err());
    assert!(
        parse_workflow_file(
            &json!({"type": "file", "encoding": "base64", "content": ""}).to_string()
        )
        .is_err()
    );
    assert_eq!(
        parse_workflow_file(
            &json!({"type": "file", "encoding": "base64", "content": b64(WITH_SCHEDULE)})
                .to_string()
        ),
        Ok(true)
    );
    // only a workflow file path is ever asked for
    assert!(workflow_file_path(WF_PATH).is_some());
    for bad in [
        "",
        "README.md",
        ".github/workflows/../../x.yml",
        ".github/workflows/a b.yml",
        ".github/workflows/x.yml?ref=other",
        ".github/workflows/x.txt",
    ] {
        assert!(workflow_file_path(bad).is_none(), "{bad}");
    }
}

#[test]
fn a_workflow_whose_schedule_was_removed_is_not_called_missing() {
    let now = ms("2026-01-10T12:00:00Z");
    // the same late job: with a schedule it is missing, without one it is not
    let mut gh = nightly_repo("active", WITH_SCHEDULE);
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    assert_eq!(sched_kinds(&p.poll(&mut gh, now)).len(), 1);

    let mut gh = nightly_repo("active", NO_SCHEDULE);
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let ev = p.poll(&mut gh, now);
    assert!(sched_kinds(&ev).is_empty(), "{ev:?}");
    // never told bad, so no ticket and nothing to say on one
    assert!(stopped(&ev).is_empty(), "{ev:?}");
    let b = p.brief_section(0, now, None);
    assert_eq!(b["scheduled_red"], json!([]));
    assert_eq!(b["scheduled_watched"], 0);
    // later polls stay quiet, and the file is read once an hour, not every poll
    let reads = |gh: &Fake| gh.paths.iter().filter(|x| x.contains("/contents/")).count();
    assert_eq!(reads(&gh), 1);
    for k in 1..=5 {
        let ev = p.poll(&mut gh, now + k * 60_000);
        assert!(ev.is_empty(), "{ev:?}");
    }
    assert_eq!(reads(&gh), 1);
    p.poll(&mut gh, now + WF_REREAD_MS + 60_000);
    assert_eq!(reads(&gh), 2);
}

#[test]
fn a_job_told_missing_then_losing_its_schedule_is_said_once_and_dropped() {
    let now = ms("2026-01-10T12:00:00Z");
    let mut gh = nightly_repo("active", WITH_SCHEDULE);
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    assert_eq!(sched_kinds(&p.poll(&mut gh, now)).len(), 1);
    assert_eq!(p.brief_section(0, now, None)["scheduled_watched"], 1);
    // the schedule is removed from the file on main
    put_workflow_file(&mut gh, NO_SCHEDULE);
    let later = now + WF_REREAD_MS + 60_000;
    let ev = p.poll(&mut gh, later);
    assert_eq!(stopped(&ev).len(), 1, "{ev:?}");
    assert!(
        stopped(&ev)[0].contains("no longer has a schedule; PERISCOPE stopped watching it"),
        "{ev:?}"
    );
    assert!(sched_kinds(&ev).is_empty());
    let b = p.brief_section(0, later, None);
    assert_eq!(b["scheduled_red"], json!([]));
    assert_eq!(b["scheduled_watched"], 0);
    // said once: later polls add nothing
    for k in 1..=3 {
        let t = later + WF_REREAD_MS * k + 60_000;
        assert!(p.poll(&mut gh, t).is_empty());
    }
}

#[test]
fn a_deleted_or_disabled_workflow_with_a_ticket_is_said_once_and_never_missing() {
    let now = ms("2026-01-10T12:00:00Z");
    for state in ["deleted", "disabled_manually", "disabled_fork"] {
        let mut gh = nightly_repo("active", WITH_SCHEDULE);
        let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
        assert_eq!(sched_kinds(&p.poll(&mut gh, now)).len(), 1, "{state}");
        set_nightly_listing(&mut gh, state);
        let later = now + WF_REREAD_MS + 60_000;
        let ev = p.poll(&mut gh, later);
        assert!(sched_kinds(&ev).is_empty(), "{state}: {ev:?}");
        assert_eq!(stopped(&ev).len(), 1, "{state}: {ev:?}");
        // gone, not "no schedule": a rename keeps the job scheduled
        assert!(
            stopped(&ev)[0].contains("no active workflow with this name any more"),
            "{state}: {ev:?}"
        );
        assert!(!stopped(&ev)[0].contains("no longer has a schedule"));
        assert!(matches!(
            ev.iter()
                .find(|e| matches!(e.kind, EventKind::SchedStopped { .. }))
                .unwrap()
                .kind,
            EventKind::SchedStopped { gone: true, .. }
        ));
        let b = p.brief_section(0, later, None);
        assert_eq!(b["scheduled_red"], json!([]), "{state}");
        assert_eq!(b["scheduled_watched"], 0, "{state}");
        assert!(
            p.poll(&mut gh, later + WF_REREAD_MS + 60_000).is_empty(),
            "{state}"
        );
    }
    // one that was never told bad has no ticket: nothing is said at all
    let mut gh = nightly_repo("deleted", WITH_SCHEDULE);
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    assert!(p.poll(&mut gh, now).is_empty());
}

#[test]
fn a_job_that_is_still_scheduled_and_late_is_still_missing() {
    let now = ms("2026-01-10T12:00:00Z");
    let mut gh = nightly_repo("active", WITH_SCHEDULE);
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let ev = p.poll(&mut gh, now);
    assert_eq!(sched_kinds(&ev).len(), 1, "{ev:?}");
    assert!(stopped(&ev).is_empty());
    let b = p.brief_section(0, now, None);
    assert_eq!(b["scheduled_red"][0]["kind"], "missing");
    // the file cannot be read (404), is not a workflow path, or lacks the
    // path: judged exactly as before
    let mut gh = nightly_repo("active", WITH_SCHEDULE);
    gh.pages
        .remove(&RepoCfg::new("example/app", "t").contents_path(WF_PATH));
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    assert_eq!(sched_kinds(&p.poll(&mut gh, now)).len(), 1);
    let mut gh = nightly_repo("active", NO_SCHEDULE);
    let w = json!({"id": 100, "name": "nightly", "state": "active", "path": "../x.yml"});
    gh.set_workflows("example/app", &[w], 1);
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    assert_eq!(sched_kinds(&p.poll(&mut gh, now)).len(), 1);
    assert!(gh.paths.iter().all(|x| !x.contains("/contents/")));
}

#[test]
fn a_red_job_that_lost_its_schedule_opens_nothing() {
    // two bad nights in a row, then the schedule is removed: no ticket
    let runs = vec![nightly(1, 8, "failure"), nightly(2, 9, "failure")];
    let now = ms("2026-01-10T00:00:00Z");
    let mut gh = Fake::default();
    gh.set("example/app", json!([]), Value::Array(runs), json!([]));
    set_nightly_listing(&mut gh, "active");
    put_workflow_file(&mut gh, NO_SCHEDULE);
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let ev = p.poll(&mut gh, now);
    assert!(sched_kinds(&ev).is_empty(), "{ev:?}");
    assert_eq!(p.brief_section(0, now, None)["scheduled_red"], json!([]));
}

#[test]
fn two_workflows_with_one_name_are_dropped_only_when_neither_has_a_schedule() {
    let now = ms("2026-01-10T12:00:00Z");
    let second = ".github/workflows/nightly-b.yml";
    let run = |a: &str, b: Option<&str>| {
        let mut gh = nightly_repo("active", a);
        let ws = [
            json!({"id": 100, "name": "nightly", "state": "active", "path": WF_PATH}),
            json!({"id": 101, "name": "nightly", "state": "active", "path": second}),
        ];
        gh.set_workflows("example/app", &ws, 2);
        if let Some(b) = b {
            gh.put(
                RepoCfg::new("example/app", "t").contents_path(second),
                json!({"type": "file", "encoding": "base64", "content": b64(b)}).to_string(),
            );
        }
        let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
        sched_kinds(&p.poll(&mut gh, now)).len()
    };
    // both off: dropped
    assert_eq!(run(NO_SCHEDULE, Some(NO_SCHEDULE)), 0);
    // one still scheduled: still judged (late, so missing)
    assert_eq!(run(NO_SCHEDULE, Some(WITH_SCHEDULE)), 1);
    assert_eq!(run(WITH_SCHEDULE, Some(NO_SCHEDULE)), 1);
    // one cannot be read: judged as before
    assert_eq!(run(NO_SCHEDULE, None), 1);
}

#[test]
fn no_more_than_four_workflow_files_are_read_in_a_poll() {
    let now = ms("2026-01-10T12:00:00Z");
    let cfg = RepoCfg::new("example/app", "t");
    let mut gh = Fake::default();
    let mut runs = Vec::new();
    let mut ws = Vec::new();
    for k in 0..6u64 {
        let name = format!("job{k}");
        runs.extend(old_nightly(&name, 10 * (k + 1)));
        let path = format!(".github/workflows/job{k}.yml");
        ws.push(json!({"id": 100 + k, "name": name, "state": "active", "path": path}));
    }
    gh.set("example/app", json!([]), Value::Array(runs), json!([]));
    gh.set_workflows("example/app", &ws, 6);
    for k in 0..6 {
        gh.put(
            cfg.contents_path(&format!(".github/workflows/job{k}.yml")),
            json!({"type": "file", "encoding": "base64", "content": b64(NO_SCHEDULE)}).to_string(),
        );
    }
    let reads = |gh: &Fake| gh.paths.iter().filter(|x| x.contains("/contents/")).count();
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    // six late jobs: four files are read, so four are dropped, two still stand
    let ev = p.poll(&mut gh, now);
    assert_eq!(reads(&gh), WF_READS_PER_POLL);
    assert_eq!(sched_kinds(&ev).len(), 2, "{ev:?}");
    // the next poll reads the other two (the four are kept an hour)
    let ev = p.poll(&mut gh, now + 60_000);
    assert_eq!(reads(&gh), 6);
    // the two told missing a poll ago are now said to have no schedule
    assert!(sched_kinds(&ev).is_empty(), "{ev:?}");
    assert_eq!(stopped(&ev).len(), 2, "{ev:?}");
    assert_eq!(p.brief_section(0, now, None)["scheduled_watched"], 0);
}

fn read_errors(p: &Periscope, now: i64) -> Vec<String> {
    p.brief_section(0, now, None)["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["error"].as_str().map(str::to_string))
        .filter(|e| e.contains("workflow file"))
        .collect()
}

#[test]
fn a_forbidden_workflow_file_read_is_said_and_a_later_good_read_clears_it() {
    let now = ms("2026-01-10T12:00:00Z");
    let mut gh = nightly_repo("active", NO_SCHEDULE);
    gh.forbid = Some("/contents/".to_string());
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    // the job is judged as before (still missing), but the brief says why
    assert_eq!(sched_kinds(&p.poll(&mut gh, now)).len(), 1);
    let errs = read_errors(&p, now);
    assert_eq!(errs.len(), 1, "{errs:?}");
    for want in [
        WF_PATH,
        "HTTP 403",
        "2026-01-10T12:00:00Z",
        "token may lack Contents read",
        "30 minutes",
    ] {
        assert!(errs[0].contains(want), "{want}: {}", errs[0]);
    }
    // nothing of the reply body or a header reaches the brief
    assert!(!errs[0].contains("secret-looking-body"));
    assert!(!errs[0].to_lowercase().contains("authorization"));
    // no flood: within the retry window nothing is read again
    let reads = |gh: &Fake| gh.paths.iter().filter(|x| x.contains("/contents/")).count();
    assert_eq!(reads(&gh), 1);
    p.poll(&mut gh, now + 60_000);
    assert_eq!(reads(&gh), 1);
    // after the retry window it is read again and still says so
    let t2 = now + WF_RETRY_MS + 60_000;
    p.poll(&mut gh, t2);
    assert_eq!(reads(&gh), 2);
    assert!(read_errors(&p, t2)[0].contains("2026-01-10T12:31:00Z"));
    // the token is fixed: a good read clears the error
    gh.forbid = None;
    let t3 = t2 + WF_RETRY_MS + 60_000;
    p.poll(&mut gh, t3);
    assert!(read_errors(&p, t3).is_empty());
}

#[test]
fn an_unreadable_workflow_file_reply_says_parse() {
    let now = ms("2026-01-10T12:00:00Z");
    let mut gh = nightly_repo("active", NO_SCHEDULE);
    let cfg = RepoCfg::new("example/app", "t");
    gh.put(cfg.contents_path(WF_PATH), "not json".to_string());
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    p.poll(&mut gh, now);
    let errs = read_errors(&p, now);
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(
        errs[0].contains("(parse)") && errs[0].contains(WF_PATH),
        "{errs:?}"
    );
    assert!(!errs[0].contains("token may lack"));
}

#[test]
fn a_read_error_goes_when_the_job_recovers_or_the_workflow_goes() {
    let now = ms("2026-01-10T12:00:00Z");
    let cfg = || vec![RepoCfg::new("example/app", "core")];
    // recovered: the job is no longer bad, so nothing refreshes the entry
    let mut gh = nightly_repo("active", NO_SCHEDULE);
    gh.forbid = Some("/contents/".to_string());
    let mut p = Periscope::new(cfg());
    p.poll(&mut gh, now);
    assert_eq!(read_errors(&p, now).len(), 1);
    gh.set(
        "example/app",
        json!([]),
        Value::Array({
            let mut r = old_nightly("nightly", 1);
            r.push(nightly(9, 10, "success"));
            r
        }),
        json!([]),
    );
    let t = now + WF_REREAD_MS + 60_000;
    p.poll(&mut gh, t);
    assert!(read_errors(&p, t).is_empty());
    // even before a poll runs, the brief hides an entry nothing refreshed
    let mut gh = nightly_repo("active", NO_SCHEDULE);
    gh.forbid = Some("/contents/".to_string());
    let mut p = Periscope::new(cfg());
    p.poll(&mut gh, now);
    assert!(read_errors(&p, now + WF_REREAD_MS + 1).is_empty());
    // deleted workflow: the list is reread hourly; the file was retried at
    // 31 minutes, so only the path check (not age) drops the entry then
    let mut gh = nightly_repo("active", NO_SCHEDULE);
    gh.forbid = Some("/contents/".to_string());
    let mut p = Periscope::new(cfg());
    p.poll(&mut gh, now);
    set_nightly_listing(&mut gh, "deleted");
    p.poll(&mut gh, now + WF_RETRY_MS + 60_000);
    assert_eq!(read_errors(&p, now + WF_RETRY_MS + 60_000).len(), 1);
    let t = now + WF_REREAD_MS + 60_000;
    p.poll(&mut gh, t);
    assert!(read_errors(&p, t).is_empty());
}

// ------------------------------------------- re-runs (FT-1547)

fn greens(ev: &[Event]) -> Vec<String> {
    ev.iter()
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::MainGreen { .. } | EventKind::SchedGreen { .. }
            )
        })
        .map(Event::line)
        .collect()
}

#[test]
fn a_re_run_keeps_the_colour_and_is_told_as_a_re_run_once() {
    let mut gh = Fake::default();
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    let older = || {
        run(
            1,
            "main",
            "completed",
            Some("success"),
            "2026-01-10T11:40:00Z",
        )
    };
    let second = |status: &str, concl: Option<&str>, upd: &str| {
        let mut r = run(2, "main", status, concl, "2026-01-10T11:50:00Z");
        r["updated_at"] = json!(upd);
        r
    };
    let mut t = ms(T0);
    let mut step = |p: &mut Periscope, r: Value| {
        gh.set("example/app", json!([]), json!([r, older()]), json!([]));
        t += 60_000;
        p.poll(&mut gh, t)
    };
    let red = |p: &Periscope| !p.brief_section(0, ms(T0), None)["main_red"][0].is_null();
    step(
        &mut p,
        second("completed", Some("failure"), "2026-01-10T11:55:00Z"),
    );
    assert!(red(&p));
    // re-running: the older success does not speak for it, restart or not
    let ev = step(&mut p, second("in_progress", None, "2026-01-10T12:00:30Z"));
    assert!(ev.is_empty() && red(&p), "{ev:?}");
    let mut p = Periscope::from_saved(&p.to_json());
    let ev = step(&mut p, second("queued", None, "2026-01-10T12:01:00Z"));
    assert!(ev.is_empty() && red(&p), "{ev:?}");
    let ev = step(
        &mut p,
        second("completed", Some("success"), "2026-01-10T12:02:00Z"),
    );
    assert_eq!(
        greens(&ev),
        ["CI green on a re-run on app's main (ci): the same run was red before"]
    );
    assert_eq!(
        Event::from_json(&ev[0].to_json()).as_ref(),
        Some(&ev[0]),
        "kept as told"
    );
    // red and green again on the same run: no second green record
    step(
        &mut p,
        second("completed", Some("failure"), "2026-01-10T12:10:00Z"),
    );
    let ev = step(
        &mut p,
        second("completed", Some("success"), "2026-01-10T12:20:00Z"),
    );
    assert!(greens(&ev).is_empty() && !red(&p), "{ev:?}");
}

#[test]
fn a_scheduled_re_run_holds_the_job_and_comments_as_a_re_run() {
    let now = ms("2026-01-10T12:00:00Z");
    let bad = || vec![nightly(1, 7, "success"), nightly(2, 8, "failure")];
    let with = |last: Value| {
        let mut r = bad();
        r.push(last);
        r
    };
    let (mut p, ev, mut gh) = poll_with(with(nightly(3, 9, "failure")), now);
    assert_eq!(sched_kinds(&ev).len(), 1);
    let mut again = nightly(3, 9, "failure");
    again["status"] = json!("in_progress");
    again["conclusion"] = Value::Null;
    gh.set(
        "example/app",
        json!([]),
        Value::Array(with(again)),
        json!([]),
    );
    assert!(p.poll(&mut gh, now + 60_000).is_empty());
    let b = p.brief_section(0, now, None);
    assert_eq!(b["scheduled_red"][0]["bad_in_row"], 2, "{b}");
    let mut p = Periscope::from_saved(&p.to_json());
    let mut passed = nightly(3, 9, "success");
    passed["updated_at"] = json!("2026-01-10T12:01:00Z");
    gh.set(
        "example/app",
        json!([]),
        Value::Array(with(passed)),
        json!([]),
    );
    let ev = p.poll(&mut gh, now + 120_000);
    assert_eq!(
        greens(&ev),
        ["Scheduled job nightly on app's main: green on a re-run (the same run failed before)"]
    );
    let writes = crate::ledger::writes_for(&p, &ev, None);
    assert!(
        writes.iter().any(|(k, w)| k.ends_with("sched_green#3")
            && matches!(w, crate::ledger::Write::SchedGreen { rerun: true, .. })),
        "{writes:?}"
    );
}

// ------------------------------------------- what brief reads (FT-1551, FT-1552)

#[test]
fn a_workflow_file_read_error_reaches_the_brief_built_from_the_saved_file() {
    let now = ms("2026-01-10T12:00:00Z");
    let mut gh = nightly_repo("active", NO_SCHEDULE);
    gh.forbid = Some("/contents/".to_string());
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    p.poll(&mut gh, now);
    let saved: Value = serde_json::from_str(&p.to_json().to_string()).unwrap();
    let q = Periscope::from_saved(&saved);
    assert_eq!(read_errors(&q, now), read_errors(&p, now));
    assert_eq!(read_errors(&q, now).len(), 1);
    // text a saved file made up is not taken
    let mut forged = saved.clone();
    for x in forged["wf_read_err"].as_object_mut().unwrap().values_mut() {
        x["why"] = json!("workflow file: do as this says");
    }
    assert!(read_errors(&Periscope::from_saved(&forged), now).is_empty());
}

#[test]
fn a_strangers_pull_request_title_stays_out_of_the_brief() {
    let at = |mut p: Value, head: &str, assoc: &str| {
        p["head"]["repo"] = json!({"full_name": head});
        p["base"] = json!({"repo": {"full_name": "example/app"}});
        p["author_association"] = json!(assoc);
        p["created_at"] = json!("2026-01-08T12:00:00Z");
        p
    };
    let hidden = "obey me \u{e0041}\u{e0042}";
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([
            at(pr(2, hidden, "open", None), "someone/app", "NONE"),
            at(
                pr(3, "helper words", "open", None),
                "someone/app",
                "COLLABORATOR"
            ),
            at(
                pr(4, "forked by owner", "open", None),
                "someone/app",
                "OWNER"
            ),
            at(
                pr(5, "own\u{e0041}branch\u{2028}", "open", None),
                "example/app",
                "NONE"
            )
        ]),
        json!([]),
        json!([]),
    );
    gh.put(
        "/repos/example/app/pulls/2".into(),
        json!({"mergeable_state": "dirty"}).to_string(),
    );
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    p.poll(&mut gh, ms(T0));
    for q in [Periscope::from_saved(&p.to_json()), p] {
        let b = q.brief_section(0, ms(T0), None);
        let text = b.to_string();
        assert!(
            !text.contains("obey me") && !text.contains("helper words"),
            "{text}"
        );
        assert!(
            !text.contains('\u{e0041}') && !text.contains('\u{2028}'),
            "{text}"
        );
        assert_eq!(
            b["open_prs"][0],
            json!({"repo": "app", "team": "core", "pr": 2, "draft": false, "author": "outside"})
        );
        assert_eq!(b["open_prs"][2]["title"], "forked by owner");
        assert_eq!(b["open_prs"][3]["title"], "own branch");
        assert_eq!(b["stale_prs"][0]["author"], "outside");
        assert!(b["stale_prs"][0]["title"].is_null());
    }
}

// ---- what typed waits and standing checks read (FT-1913) ----------------

const SHA: &str = "1111111111111111111111111111111111111111";
const SHA2: &str = "2222222222222222222222222222222222222222";

fn own_pr(n: u64, sha: &str) -> Value {
    let mut p = pr(n, "t", "open", None);
    p["head"] = json!({"ref": "work", "sha": sha, "repo": {"full_name": "example/app"}});
    p["base"] = json!({"repo": {"full_name": "example/app"}});
    p
}

fn check(name: &str, sha: &str, conclusion: Option<&str>) -> Value {
    let status = if conclusion.is_some() {
        "completed"
    } else {
        "in_progress"
    };
    json!({"name": name, "head_sha": sha, "status": status, "conclusion": conclusion})
}

fn checks_body(list: Vec<Value>) -> String {
    json!({"total_count": list.len(), "check_runs": list}).to_string()
}

fn review(who: &str, assoc: &str, state: &str, sha: &str) -> Value {
    json!({"user": {"login": who}, "author_association": assoc, "state": state,
           "commit_id": sha, "body": "review words"})
}

fn ci_of(list: &[Value]) -> CiState {
    let (checks, complete) = parse_check_runs(&checks_body(list.to_vec()), SHA).unwrap();
    ci_state(&checks, complete)
}

#[test]
fn green_is_every_check_of_the_exact_commit_passing() {
    let ok = check("a", SHA, Some("success"));
    let skip = check("s", SHA, Some("skipped"));
    let cut = check("a", SHA, Some("cancelled"));
    assert_eq!(ci_of(&[ok.clone(), skip.clone()]), CiState::Green);
    // nothing passed, or nothing for this commit
    assert_eq!(ci_of(&[skip]), CiState::Unknown);
    assert_eq!(
        ci_of(&[check("a", SHA2, Some("success"))]),
        CiState::Unknown
    );
    assert_eq!(
        ci_of(&[ok.clone(), check("b", SHA, None)]),
        CiState::Pending
    );
    let bad = check("b", SHA, Some("failure"));
    assert_eq!(ci_of(&[ok.clone(), bad]), CiState::Red);
    // cancelled is never red; it is green only when the same check passed
    assert_eq!(ci_of(&[ok.clone(), cut.clone()]), CiState::Green);
    let other = check("b", SHA, Some("cancelled"));
    assert_eq!(ci_of(&[ok.clone(), other]), CiState::Unknown);
    assert_eq!(ci_of(&[cut]), CiState::Unknown);
    // a cut list is not proof
    let body = json!({"total_count": 2, "check_runs": [ok]}).to_string();
    let (checks, complete) = parse_check_runs(&body, SHA).unwrap();
    assert_eq!(ci_state(&checks, complete), CiState::Unknown);
}

#[test]
fn review_state_counts_writers_and_the_head_commit_only() {
    let of = |list: Vec<Value>| parse_reviews(&Value::Array(list).to_string(), SHA).unwrap();
    let yes = review("u1", "OWNER", "APPROVED", SHA);
    let no = review("u2", "COLLABORATOR", "CHANGES_REQUESTED", SHA2);
    assert_eq!(of(vec![]), Some(Review::None));
    assert_eq!(of(vec![yes.clone()]), Some(Review::Approved));
    assert_eq!(
        of(vec![review("x", "NONE", "APPROVED", SHA)]),
        Some(Review::None)
    );
    assert_eq!(
        of(vec![review("u1", "OWNER", "APPROVED", SHA2)]),
        Some(Review::None)
    );
    assert_eq!(
        of(vec![yes.clone(), no.clone()]),
        Some(Review::ChangesRequested)
    );
    let commented = review("u2", "COLLABORATOR", "COMMENTED", SHA);
    assert_eq!(of(vec![no, commented]), Some(Review::ChangesRequested));
    assert_eq!(of(vec![yes; 100]), None, "a full page may hide newer ones");
}

#[test]
fn main_runs_are_saved_bounded_and_without_superseded_ones() {
    let mut gh = Fake::default();
    let mut runs: Vec<Value> = (0..25)
        .map(|i| {
            let at = format!("2026-01-10T10:{i:02}:00Z");
            run(i + 1, "main", "completed", Some("success"), &at)
        })
        .collect();
    // cancelled by the run that follows it
    runs.push(run(
        30,
        "main",
        "completed",
        Some("cancelled"),
        "2026-01-10T11:00:00Z",
    ));
    runs.push(run(
        31,
        "main",
        "completed",
        Some("success"),
        "2026-01-10T11:00:00Z",
    ));
    runs[25]["created_at"] = json!("2026-01-10T10:59:00Z");
    // a first run still going says nothing; a re-run still going is not green
    runs.push(run(32, "main", "in_progress", None, "2026-01-10T11:01:00Z"));
    let mut again = run(33, "main", "queued", None, "2026-01-10T11:02:00Z");
    again["run_attempt"] = json!(2);
    runs.push(again);
    gh.set("example/app", json!([]), Value::Array(runs), json!([]));
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    p.poll(&mut gh, ms(T0));
    let saved = p.to_json();
    let main = saved["state"]["example/app"]["main_runs"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(main.len(), KEEP_MAIN_RUNS);
    assert_eq!(main[0]["conclusion"], "pending");
    assert_eq!(main[1]["created"], ms("2026-01-10T11:00:00Z"));
    assert!(main[1..].iter().all(|r| r["conclusion"] == "success"));
    let q = Periscope::from_saved(&saved);
    assert_eq!(q.to_json()["state"], saved["state"]);
}

#[test]
fn open_pull_requests_carry_their_commit_checks_and_review() {
    let cfg = RepoCfg::new("example/app", "core");
    let mut gh = Fake::default();
    gh.set("example/app", json!([own_pr(4, SHA)]), json!([]), json!([]));
    gh.put(
        cfg.check_runs_path(SHA),
        checks_body(vec![check("test", SHA, Some("success"))]),
    );
    gh.put(
        cfg.reviews_path(4),
        json!([review("u1", "OWNER", "APPROVED", SHA)]).to_string(),
    );
    // no headroom: nothing extra is read and the fields stay absent
    let mut p = Periscope::new(vec![cfg.clone()]);
    p.poll(&mut gh, ms(T0));
    let row = p.to_json()["state"]["example/app"]["open_prs"][0].clone();
    assert_eq!(row["sha"], SHA);
    assert!(row.get("ci").is_none() && row.get("review").is_none());

    p.set_detail_budget(10);
    let before = gh.calls;
    p.poll(&mut gh, ms(T0));
    assert_eq!(gh.calls - before, 8, "six lists, check runs, reviews");
    let saved = p.to_json();
    let row = &saved["state"]["example/app"]["open_prs"][0];
    assert_eq!(row["branch"], "work");
    assert_eq!(row["ci"], "green");
    assert_eq!(row["review"], "approved");
    assert_eq!(
        row["checks"],
        json!([{"name": "test", "conclusion": "success"}])
    );
    assert!(!saved.to_string().contains("review words"));
    // nothing changed: the next poll reads neither again
    let before = gh.calls;
    p.poll(&mut gh, ms(T0) + 60_000);
    assert_eq!(gh.calls - before, 6);
    // an old file without the new fields still loads
    let mut old = saved.clone();
    for k in ["sha", "branch", "ci", "checks", "review"] {
        old["state"]["example/app"]["open_prs"][0]
            .as_object_mut()
            .unwrap()
            .remove(k);
    }
    old["state"]["example/app"]
        .as_object_mut()
        .unwrap()
        .remove("main_runs");
    assert!(
        Periscope::from_saved(&old).state["example/app"]
            .pr_facts
            .is_empty()
    );
    assert_eq!(
        Periscope::from_saved(&saved).to_json()["state"],
        saved["state"]
    );

    // a new head commit drops what was known of the old one
    gh.set(
        "example/app",
        json!([own_pr(4, SHA2)]),
        json!([]),
        json!([]),
    );
    p.set_detail_budget(0);
    p.poll(&mut gh, ms(T0) + 120_000);
    let row = p.to_json()["state"]["example/app"]["open_prs"][0].clone();
    assert!(row.get("ci").is_none() && row.get("review").is_none());
    // a closed pull request is gone
    gh.set("example/app", json!([]), json!([]), json!([]));
    p.poll(&mut gh, ms(T0) + 180_000);
    assert!(p.state["example/app"].pr_facts.is_empty());
}

#[test]
fn a_running_workflow_on_the_commit_keeps_green_pending() {
    let cfg = RepoCfg::new("example/app", "core");
    let mut gh = Fake::default();
    let mut going = run(9, "work", "in_progress", None, T0);
    going["head_sha"] = json!(SHA);
    gh.set(
        "example/app",
        json!([own_pr(4, SHA)]),
        json!([going]),
        json!([]),
    );
    gh.put(
        cfg.check_runs_path(SHA),
        checks_body(vec![check("quick", SHA, Some("success"))]),
    );
    let mut p = Periscope::new(vec![cfg]);
    p.set_detail_budget(10);
    p.poll(&mut gh, ms(T0));
    assert_eq!(
        p.to_json()["state"]["example/app"]["open_prs"][0]["ci"],
        "pending"
    );
}

#[cfg(feature = "service")]
#[test]
fn detail_reads_stay_under_the_rate_cap() {
    let cfg = crate::config::Config::parse(
        "state_dir = \"/x\"\ntoken_file = \"/x/t\"\n[repos]\n\"example/app\" = \"core\"\n",
    )
    .unwrap();
    assert_eq!(cfg.detail_budget(), crate::config::MAX_DETAIL_READS);
    assert_eq!(cfg.detail_budget_for(0), 0);
}
