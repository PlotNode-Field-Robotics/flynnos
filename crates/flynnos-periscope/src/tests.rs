//! Synthetic repositories only (`example/app`, `example/lab`).

use super::*;

const T0: &str = "2026-01-10T12:00:00Z";

fn ms(s: &str) -> i64 {
    parse_time(s).unwrap()
}

/// A fake GitHub: path -> (etag, body); counts calls and 304s.
#[derive(Default)]
struct Fake {
    pages: HashMap<String, (String, String)>,
    fail: Option<String>,
    calls: usize,
    not_modified: usize,
}

impl Fake {
    fn set(&mut self, repo: &str, pulls: Value, runs: Value, rels: Value) {
        for (path, body) in [
            (
                format!("/repos/{repo}/pulls?state=all&sort=updated&direction=desc&per_page=30"),
                pulls,
            ),
            (
                format!("/repos/{repo}/actions/runs?per_page=30"),
                json!({ "workflow_runs": runs }),
            ),
            (format!("/repos/{repo}/releases?per_page=5"), rels),
        ] {
            let body = body.to_string();
            let etag = format!("\"{}\"", body.len());
            self.pages.insert(path, (etag, body));
        }
    }
}

impl Http for Fake {
    fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Resp, String> {
        self.calls += 1;
        if let Some(f) = &self.fail
            && path.contains(f.as_str())
        {
            return Ok(Resp {
                status: 502,
                etag: None,
                body: String::new(),
            });
        }
        let Some((e, b)) = self.pages.get(path) else {
            return Ok(Resp {
                status: 404,
                etag: None,
                body: String::new(),
            });
        };
        if etag == Some(e.as_str()) {
            self.not_modified += 1;
            return Ok(Resp {
                status: 304,
                etag: Some(e.clone()),
                body: String::new(),
            });
        }
        Ok(Resp {
            status: 200,
            etag: Some(e.clone()),
            body: b.clone(),
        })
    }
}

fn pr(n: u64, title: &str, state: &str, merged: Option<&str>) -> Value {
    json!({"number": n, "title": title, "state": state, "draft": false,
           "merged_at": merged, "user": {"login": "bot"}, "head": {"ref": format!("b-{n}")},
           "updated_at": merged.unwrap_or(T0), "body": "Sea: FT-7"})
}

fn run(id: u64, wf: &str, branch: &str, status: &str, concl: Option<&str>, at: &str) -> Value {
    json!({"id": id, "name": wf, "head_branch": branch, "status": status,
           "conclusion": concl, "updated_at": at, "html_url": format!("https://example.invalid/run/{id}")})
}

fn two() -> Vec<RepoCfg> {
    vec![
        RepoCfg::new("example/app", "core"),
        RepoCfg::new("example/lab", "lab"),
    ]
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
    assert_eq!(parse_time("2026-12-09 17:42:09Z"), None);
    assert_eq!(parse_time("2026-13-09T17:42:09Z"), None);
    assert_eq!(parse_time("2026-12-09T17:42:09-07:00"), None);
    assert_eq!(parse_time(""), None);
}

#[test]
fn ticket_references_are_whole_ids_only() {
    assert_eq!(
        ft_refs("Fix (FT-12, FT-3) and FT-12 again; see ft-4"),
        vec!["FT-12", "FT-3"]
    );
    assert!(ft_refs("XFT-1 FT- FT-2a FT_3 aFT-5").is_empty());
    assert_eq!(ft_refs("branch ft/FT-07-x"), vec!["FT-7"]);
    assert_eq!(ft_refs("FT-9"), vec!["FT-9"]);
    assert!(ft_refs("FT-0000").is_empty());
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
        EventKind::Merged { refs, .. } => assert_eq!(refs, &vec!["FT-5", "FT-7"]),
        k => panic!("{k:?}"),
    }
    // nothing changed: three 304s, no new events
    assert!(p.poll(&mut gh, now + 60_000).is_empty());
    assert_eq!(gh.not_modified, 3);
    assert_eq!(gh.calls, 6);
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
    let lines: Vec<String> = ev.iter().map(Event::line).collect();
    assert_eq!(lines, vec!["app released v1"]);
}

#[test]
fn main_going_red_then_green_is_two_events_and_branches_do_not_count() {
    let mut gh = Fake::default();
    let mut p = Periscope::new(vec![RepoCfg::new("example/app", "core")]);
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                3,
                "ci",
                "main",
                "completed",
                Some("success"),
                "2026-01-10T11:00:00Z"
            ),
            run(
                4,
                "ci",
                "feature",
                "completed",
                Some("failure"),
                "2026-01-10T11:30:00Z"
            )
        ]),
        json!([]),
    );
    assert!(
        p.poll(&mut gh, ms(T0)).is_empty(),
        "green at first look is quiet"
    );
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                5,
                "ci",
                "main",
                "completed",
                Some("failure"),
                "2026-01-10T12:02:00Z"
            ),
            run(6, "ci", "main", "in_progress", None, "2026-01-10T12:03:00Z"),
            run(
                3,
                "ci",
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
    // still red: nothing new
    assert!(p.poll(&mut gh, ms(T0) + 300_000).is_empty());
    // a cancelled run changes nothing; a success turns it green
    gh.set(
        "example/app",
        json!([]),
        json!([
            run(
                8,
                "ci",
                "main",
                "completed",
                Some("cancelled"),
                "2026-01-10T12:20:00Z"
            ),
            run(
                7,
                "ci",
                "main",
                "completed",
                Some("success"),
                "2026-01-10T12:10:00Z"
            ),
            run(
                5,
                "ci",
                "main",
                "completed",
                Some("failure"),
                "2026-01-10T12:02:00Z"
            )
        ]),
        json!([]),
    );
    let ev = p.poll(&mut gh, ms(T0) + 1_500_000);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].line(), "CI green again on app's main (ci)");
    assert_eq!(p.brief_section(0, 0, None)["main_red"], json!([]));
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
fn brief_shows_what_is_new_and_the_other_teams_prs() {
    let mut gh = Fake::default();
    gh.set(
        "example/app",
        json!([
            pr(1, "core merge", "closed", Some("2026-01-10T11:00:00Z")),
            pr(2, "core open", "open", None)
        ]),
        json!([]),
        json!([]),
    );
    gh.set(
        "example/lab",
        json!([
            pr(5, "lab merge", "closed", Some("2026-01-10T11:30:00Z")),
            pr(6, "lab open", "open", None)
        ]),
        json!([]),
        json!([]),
    );
    let mut p = Periscope::new(two());
    p.poll(&mut gh, ms(T0));
    let b = p.brief_section(ms("2026-01-10T11:10:00Z"), ms(T0), Some("core"));
    assert_eq!(
        b["since"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["line"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["PR #5 merged in lab (lab): lab merge"]
    );
    assert_eq!(
        b["open_prs"],
        json!([{"repo": "lab", "team": "lab", "pr": 6,
                                       "title": "lab open", "draft": false}])
    );
    let all = p.brief_section(0, ms(T0), None);
    assert_eq!(all["since"].as_array().unwrap().len(), 2);
    assert_eq!(
        all["since"][0]["line"], "PR #5 merged in lab (lab): lab merge",
        "newest first"
    );
    assert_eq!(all["open_prs_total"], 2);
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
            "ci",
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
    let saved = p.to_json();
    let text = saved.to_string();
    let mut q = Periscope::from_json(
        vec![RepoCfg::new("example/app", "core")],
        &serde_json::from_str(&text).unwrap(),
    );
    assert_eq!(q.events().count(), 2, "lab's event dropped with its repo");
    assert_eq!(q.brief_section(0, ms(T0), None)["open_prs_total"], 1);
    assert_eq!(
        q.brief_section(0, ms(T0), None)["main_red"],
        json!([{"repo": "app", "workflow": "ci"}])
    );
    // ETags are not saved: everything is read again, nothing reported again
    let before = gh.calls;
    assert!(q.poll(&mut gh, ms(T0) + 60_000).is_empty());
    assert_eq!(gh.calls - before, 3);
    // a broken file starts fresh rather than failing
    let fresh = Periscope::from_json(two(), &json!({"periscope": 99}));
    assert_eq!(fresh.events().count(), 0);
}

#[test]
fn events_round_trip_through_json() {
    let e = Event {
        repo: "example/app".into(),
        team: "core".into(),
        at_ms: 5,
        kind: EventKind::MainRed {
            workflow: "ci".into(),
            url: "u".into(),
        },
    };
    assert_eq!(Event::from_json(&e.to_json()), Some(e));
    assert_eq!(Event::from_json(&json!({"kind": "other"})), None);
}
