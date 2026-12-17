//! The Portal's GitHub screen, daemon side (Portal stage 6).
//!
//! The data is PERISCOPE's saved state, the one file the MCP `brief` reads its
//! `github` block from (`[sextant].periscope_state`). This is never a second
//! GitHub client: nothing here has a token or opens a connection, and the
//! file is read through the same guarded reader (no symlinks, regular files
//! only, size limit). The view itself is built by PERISCOPE
//! ([`flynnos_periscope::Periscope::portal_section`]); this module adds what
//! only the daemon knows: whether anything is configured, whether PERISCOPE
//! has reported at all, and whether what it reported is stale.
//!
//! No fake data (RL-16): with no state path the answer says "not
//! configured"; with a path but no readable state it says PERISCOPE has not
//! reported; an old observation is marked `stale` and keeps its real age.

use flynnos_portal_api::GithubSource;
use serde_json::{Value, json};
use std::path::PathBuf;

/// PERISCOPE polls about once a minute; an observation older than this many
/// seconds is shown as stale.
pub const STALE_AFTER_S: i64 = 600;

/// The Portal's `GET /api/v1/github` reads PERISCOPE's saved state through this.
pub struct GithubView {
    state: Option<PathBuf>,
}

impl GithubView {
    pub fn new(state: Option<PathBuf>) -> GithubView {
        GithubView { state }
    }

    /// The answer as of `now_ms`.
    pub fn view_at(&self, now_ms: i64) -> Value {
        let Some(path) = &self.state else {
            return json!({
                "configured": false, "reported": false, "stale": false,
                "now_ms": now_ms, "repos": [], "errors": [],
            });
        };
        let section = flynnos_mcp::brief::read_periscope_state(path)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|v| flynnos_periscope::Periscope::from_saved(&v))
            .filter(|p| !p.repos().is_empty())
            .map(|p| p.portal_section(now_ms));
        let Some(mut v) = section else {
            return json!({
                "configured": true, "reported": false, "stale": true,
                "stale_after_s": STALE_AFTER_S, "age_s": null,
                "now_ms": now_ms, "repos": [], "errors": [],
                "provenance": "outside",
            });
        };
        let age = v["age_s"].as_i64();
        v["configured"] = json!(true);
        v["reported"] = json!(age.is_some());
        v["stale"] = json!(age.is_none_or(|a| a > STALE_AFTER_S));
        v["stale_after_s"] = json!(STALE_AFTER_S);
        v["now_ms"] = json!(now_ms);
        v
    }
}

impl GithubSource for GithubView {
    fn view(&self) -> Value {
        self.view_at(crate::up::now_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    const NOW: i64 = 1_800_000_000_000;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fos-ghview-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A synthetic saved PERISCOPE state: two repositories, one red main,
    /// polled `polled_ago_s` seconds before `NOW`.
    fn saved(polled_ago_s: i64, error: Option<&str>) -> Value {
        let polled = NOW - polled_ago_s * 1000;
        json!({
            "periscope": 2,
            "repos": [
                {"repo": "example/app", "team": "core", "main": "main"},
                {"repo": "example/lab", "team": "side", "main": "main"},
            ],
            "state": {
                "example/app": {
                    "polled": polled, "error": error,
                    "open_prs": [
                        {"pr": 3, "title": "first", "draft": false, "updated": NOW - 7_200_000},
                        {"pr": 11, "title": "second\u{7}one", "draft": true, "updated": NOW - 60_000},
                    ],
                    "runs": [
                        {"id": 1, "workflow": "ci", "status": "in_progress"},
                        {"id": 2, "workflow": "ci", "status": "queued"},
                    ],
                    "jobs": [{"run": 1, "workflow": "ci", "branch": "feature", "job": "test",
                              "status": "in_progress", "runner": "runner-1",
                              "labels": ["ubuntu-latest"], "started": NOW - 30_000}],
                },
                "example/lab": {"polled": polled, "open_prs": [], "runs": [], "jobs": []},
            },
            "main": {
                "example/app\u{1f}ci": {"red": false, "at": polled},
                "example/lab\u{1f}ci": {"red": true, "at": polled},
            },
            "seen": [], "events": [],
        })
    }

    fn write(d: &Path, v: &Value) -> PathBuf {
        let p = d.join("state.json");
        fs::write(&p, v.to_string()).unwrap();
        p
    }

    #[test]
    fn without_a_state_path_it_says_not_configured() {
        let v = GithubView::new(None).view_at(NOW);
        assert_eq!(v["configured"], false);
        assert_eq!(v["reported"], false);
        assert_eq!(v["stale"], false);
        assert_eq!(v["repos"], json!([]));
    }

    #[test]
    fn a_missing_or_unreadable_state_is_not_reported_and_stale() {
        let d = dir("missing");
        let v = GithubView::new(Some(d.join("nope.json"))).view_at(NOW);
        assert_eq!(v["configured"], true);
        assert_eq!(v["reported"], false);
        assert_eq!(v["stale"], true);
        assert_eq!(v["age_s"], Value::Null);
        let junk = d.join("junk.json");
        fs::write(&junk, "not json").unwrap();
        let v = GithubView::new(Some(junk)).view_at(NOW);
        assert_eq!(v["reported"], false);
        assert_eq!(v["repos"], json!([]));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_fresh_state_lists_red_main_first_with_real_ages() {
        let d = dir("fresh");
        let p = write(&d, &saved(45, None));
        let v = GithubView::new(Some(p)).view_at(NOW);
        assert_eq!(v["configured"], true);
        assert_eq!(v["reported"], true);
        assert_eq!(v["stale"], false);
        assert_eq!(v["age_s"], 45);
        assert_eq!(v["provenance"], "outside");
        let repos = v["repos"].as_array().unwrap();
        assert_eq!(repos[0]["repo"], "example/lab", "red main first");
        assert_eq!(repos[0]["main_state"], "red");
        assert_eq!(repos[0]["main_red"], json!(["ci"]));
        let app = &repos[1];
        assert_eq!(app["main_state"], "green");
        assert_eq!(app["runs"], json!({"running": 1, "queued": 1}));
        assert_eq!(app["open_prs"][0]["pr"], 11, "newest first");
        assert_eq!(
            app["open_prs"][0]["title"], "second one",
            "outside text cleaned"
        );
        assert_eq!(app["open_prs"][0]["draft"], true);
        assert_eq!(app["open_prs"][0]["updated_age_s"], 60);
        assert_eq!(app["open_prs"][1]["updated_age_s"], 7200);
        assert_eq!(app["jobs"][0]["job"], "test");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_old_observation_is_stale_and_keeps_its_real_age() {
        let d = dir("stale");
        let p = write(&d, &saved(STALE_AFTER_S + 1, None));
        let v = GithubView::new(Some(p)).view_at(NOW);
        assert_eq!(v["reported"], true);
        assert_eq!(v["stale"], true);
        assert_eq!(v["age_s"], STALE_AFTER_S + 1);
        // exactly at the limit it is still fresh
        let p = write(&d, &saved(STALE_AFTER_S, None));
        assert_eq!(GithubView::new(Some(p)).view_at(NOW)["stale"], false);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_poll_error_is_passed_on_per_repo_and_in_the_list() {
        let d = dir("error");
        let p = write(&d, &saved(30, Some("rate limited, try later")));
        let v = GithubView::new(Some(p)).view_at(NOW);
        assert_eq!(v["errors"][0]["repo"], "app");
        assert_eq!(v["errors"][0]["error"], "rate limited, try later");
        let app = v["repos"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["repo"] == "example/app")
            .unwrap();
        assert_eq!(app["error"], "rate limited, try later");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_symlinked_state_file_is_not_read() {
        let d = dir("link");
        let real = write(&d, &saved(10, None));
        let link = d.join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let v = GithubView::new(Some(link)).view_at(NOW);
        assert_eq!(v["reported"], false);
        assert_eq!(v["repos"], json!([]));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_view_carries_no_token_or_url_field() {
        let d = dir("shape");
        let p = write(&d, &saved(10, None));
        let text = GithubView::new(Some(p)).view_at(NOW).to_string();
        assert!(!text.contains("http"), "{text}");
        assert!(!text.to_lowercase().contains("token"), "{text}");
        let _ = fs::remove_dir_all(&d);
    }
}
