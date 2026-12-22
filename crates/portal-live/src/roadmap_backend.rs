//! The Projects roadmap's data over MCP: [`McpRoadmap`] implements
//! [`flynnos_ui_core::roadmap::RoadmapBackend`] with `get @roadmap`, on a link
//! of its own made on first use, off the UI thread. Read-only: every change
//! to a roadmap is a `plan` and `apply` from Claude or the owner.

use crate::client::McpClient;
use crate::config::CommandSpec;
use crate::text::{clean, clean_multiline};
use flynnos_ui_core::roadmap::{
    ProjectData, RoadmapBackend, RoadmapData, StageData, StageKind, StageStatus, StepData,
    TrackData,
};
use serde_json::{Value, json};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(20);
const CALL: Duration = Duration::from_secs(20);
const MAX_BYTES: u64 = 200_000;
/// Sanity caps: more than this is not a roadmap a person can read.
const MAX_PROJECTS: usize = 50;
const MAX_STAGES: usize = 200;
const MAX_STEPS: usize = 200;

pub struct McpRoadmap {
    /// `None`: PORTAL has no `[connectors.arcade]`.
    spec: Option<CommandSpec>,
    job: Option<Receiver<Result<RoadmapData, String>>>,
}

impl McpRoadmap {
    pub fn new(spec: Option<CommandSpec>) -> McpRoadmap {
        McpRoadmap { spec, job: None }
    }
}

impl RoadmapBackend for McpRoadmap {
    fn load(&mut self) {
        let (tx, rx) = channel();
        self.job = Some(rx);
        let Some(spec) = self.spec.clone() else {
            let _ = tx.send(Err("no [connectors.arcade] in flynnos.toml".to_string()));
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("portal-roadmap".into())
            .spawn({
                let tx = tx.clone();
                move || {
                    let _ = tx.send(fetch(&spec));
                }
            });
        if spawned.is_err() {
            let _ = tx.send(Err("cannot start the loader".to_string()));
        }
    }

    fn poll(&mut self) -> Option<Result<RoadmapData, String>> {
        let rx = self.job.as_ref()?;
        match rx.try_recv() {
            Ok(r) => {
                self.job = None;
                Some(r)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                Some(Err("the loader stopped".to_string()))
            }
        }
    }
}

fn fetch(spec: &CommandSpec) -> Result<RoadmapData, String> {
    let mut c = McpClient::connect(spec, CONNECT).map_err(|e| e.to_string())?;
    let r = c
        .call(
            "get",
            json!({"ids": ["@roadmap"], "max_bytes": MAX_BYTES}),
            CALL,
        )
        .map_err(|e| e.to_string())?;
    let item = r["items"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or("ARCADE has no roadmap to read (its flynnos-mcp is older than the roadmap)")?;
    Ok(parse(&item["fields"]))
}

fn s(v: &Value, k: &str) -> String {
    clean(v[k].as_str().unwrap_or(""))
}

fn n(v: &Value, k: &str) -> u32 {
    v[k].as_u64().unwrap_or(0).min(u64::from(u32::MAX)) as u32
}

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0).clamp(0.0, 1.0)
}

fn strings(v: &Value, k: &str, max: usize) -> Vec<String> {
    v[k].as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .take(max)
                .map(clean)
                .collect()
        })
        .unwrap_or_default()
}

/// The `@roadmap` registry item's fields as the lens's data. Everything is
/// cleaned (it came from outside) and bounded.
pub fn parse(fields: &Value) -> RoadmapData {
    let projects = fields["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(MAX_PROJECTS)
                .map(|p| ProjectData {
                    id: s(p, "id"),
                    name: s(p, "name"),
                    status: s(p, "status"),
                    progress: f(p, "progress"),
                    steps_done: n(p, "steps_done"),
                    steps_total: n(p, "steps_total"),
                    stages: p["stages"]
                        .as_array()
                        .map(|a| a.iter().take(MAX_STAGES).map(stage).collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    RoadmapData { projects }
}

fn stage(v: &Value) -> StageData {
    let stored = StageStatus::parse(v["status"].as_str().unwrap_or(""));
    let shown = v["effective"]
        .as_str()
        .unwrap_or(v["status"].as_str().unwrap_or(""));
    StageData {
        id: s(v, "id"),
        name: s(v, "name"),
        kind: StageKind::parse(v["type"].as_str().unwrap_or("")),
        stored,
        status: StageStatus::parse(shown),
        goal: clean_multiline(v["goal"].as_str().unwrap_or("")),
        exit: strings(v, "exit", 50),
        blocked_note: clean_multiline(v["blocked_note"].as_str().unwrap_or("")),
        effort: n(v, "effort"),
        progress: f(v, "progress"),
        steps_done: n(v, "steps_done"),
        steps_total: n(v, "steps_total"),
        needs: strings(v, "needs", 50),
        needed_by: strings(v, "needed_by", 50),
        steps: v["steps"]
            .as_array()
            .map(|a| a.iter().take(MAX_STEPS).map(step).collect())
            .unwrap_or_default(),
    }
}

fn step(v: &Value) -> StepData {
    StepData {
        id: s(v, "id"),
        text: s(v, "text"),
        effort: n(v, "effort"),
        finished: v["finished"].as_bool().unwrap_or(false),
        tracks: v["tracks"]
            .as_array()
            .map(|a| {
                a.iter()
                    .take(50)
                    .map(|t| TrackData {
                        id: s(t, "id"),
                        title: s(t, "title"),
                        closed: t["closed"].as_bool().unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_cleans_a_registry() {
        let v = json!({"projects":[{"id":"PJ-1","name":"Fly\u{1b}nn","status":"active","progress":0.5,
            "steps_done":1,"steps_total":2,"stages":[
            {"id":"ST-1","name":"Core","type":"hardware","status":"ready","effective":"waiting",
             "goal":"g","exit":["a","b"],"effort":3,"progress":2.0,"steps_done":1,"steps_total":2,
             "needs":["ST-0"],"needed_by":[],"steps":[
              {"id":"SP-1","text":"do","effort":2,"finished":true,
               "tracks":[{"id":"FT-87","title":"t","closed":true}]}]}]}]});
        let d = parse(&v);
        let p = &d.projects[0];
        assert_eq!(p.name, "Flynn", "control characters are dropped");
        let st = &p.stages[0];
        assert_eq!(st.kind, StageKind::Hardware);
        assert_eq!(st.stored, StageStatus::Ready);
        assert_eq!(st.status, StageStatus::Waiting);
        assert_eq!(st.progress, 1.0, "clamped");
        assert!(st.steps[0].tracks[0].closed);
    }

    #[test]
    fn an_empty_answer_is_an_empty_roadmap() {
        assert!(parse(&json!({})).projects.is_empty());
    }

    #[test]
    fn no_connector_is_an_error_not_a_hang() {
        let mut g = McpRoadmap::new(None);
        g.load();
        assert!(
            g.poll()
                .expect("at once")
                .unwrap_err()
                .contains("connectors.arcade")
        );
        assert!(g.poll().is_none());
    }
}
