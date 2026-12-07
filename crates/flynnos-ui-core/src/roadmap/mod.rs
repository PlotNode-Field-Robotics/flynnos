//! The Projects roadmap (GH #237, F-041 #3, F-043): a flow chart of a
//! project's stages in a full-body pop-up, and over it the stage pop-up.
//!
//! - **Chart:** stage boxes left to right, then top to bottom. The shape is
//!   the kind (software, hardware, firmware), the border colour the status,
//!   the coloured share of the border the progress, the border thickness the
//!   effort, `x/y` the steps done. Dependencies are the lines between boxes.
//! - **Letters:** `f` (the same hint key as everywhere) puts a letter on
//!   every box; typing it opens that stage.
//! - **Stage pop-up:** goal, exit requirements, dependency chips (`f` again
//!   jumps to a stage), steps with the tickets, epics, articles and assets
//!   they track.
//!
//! The data comes through [`RoadmapBackend`] (over MCP in PORTAL: `get
//! @roadmap`). The view only reads; every change to a roadmap is a `plan` and
//! `apply` of the projects ops (Claude's, or the owner's by hand).

pub mod data;
pub mod geom;
mod vm;

use crate::actions::{Action, ActionId, RegistryError, Scope};
use crate::lens::{Lens, LensOutcome, Registrar};
use crate::view::Body;
pub use data::*;
pub use vm::*;

/// The chart's overlay (a full-body pop-up) and the stage pop-up over it.
pub const OV_CHART: &str = "roadmap.chart";
pub const OV_STAGE: &str = "roadmap.stage";

/// Where the roadmap comes from.
pub trait RoadmapBackend: Send {
    /// Starts reading the roadmap; returns at once. Called on every open.
    fn load(&mut self);
    /// The finished read, once. `None` while it is still running.
    fn poll(&mut self) -> Option<Result<RoadmapData, String>>;
}

/// A backend over data already in memory (tests and demos).
pub struct FakeRoadmap {
    data: RoadmapData,
    pending: bool,
    /// Make the next load fail with this.
    pub fail: Option<String>,
    /// How many times `load` was called.
    pub loads: usize,
}

impl FakeRoadmap {
    pub fn new(data: RoadmapData) -> Self {
        FakeRoadmap {
            data,
            pending: false,
            fail: None,
            loads: 0,
        }
    }

    /// The sample roadmap the tests and the UI tour use: one project, twelve
    /// stages of three kinds in every status.
    pub fn sample() -> Self {
        FakeRoadmap::new(sample())
    }
}

impl RoadmapBackend for FakeRoadmap {
    fn load(&mut self) {
        self.loads += 1;
        self.pending = true;
    }

    fn poll(&mut self) -> Option<Result<RoadmapData, String>> {
        if !self.pending {
            return None;
        }
        self.pending = false;
        Some(match self.fail.take() {
            Some(e) => Err(e),
            None => Ok(self.data.clone()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Load {
    Idle,
    Loading,
    Ready,
    Failed(String),
}

#[derive(Clone, Debug)]
struct Popup {
    stage: String,
    step: usize,
}

/// The roadmap lens.
pub struct RoadmapLens {
    backend: Box<dyn RoadmapBackend>,
    load: Load,
    data: RoadmapData,
    project: usize,
    sel: usize,
    popup: Option<Popup>,
    labels: Vec<(String, String)>,
    typed: String,
    cols: u16,
    rows: u16,
    first_row: usize,
    pulse: bool,
}

impl RoadmapLens {
    pub fn new(backend: Box<dyn RoadmapBackend>) -> Self {
        let (cols, rows) = crate::view::doc_viewport(120, 40);
        RoadmapLens {
            backend,
            load: Load::Idle,
            data: RoadmapData::default(),
            project: 0,
            sel: 0,
            popup: None,
            labels: Vec::new(),
            typed: String::new(),
            cols,
            rows,
            first_row: 0,
            pulse: true,
        }
    }

    fn stages(&self) -> &[StageData] {
        self.data
            .projects
            .get(self.project)
            .map_or(&[][..], |p| &p.stages[..])
    }

    fn per_row(&self) -> usize {
        geom::per_row(self.cols)
    }

    fn visible_rows(&self) -> usize {
        geom::visible_rows(self.rows)
    }

    fn start_load(&mut self) {
        self.backend.load();
        if self.load != Load::Ready {
            self.load = Load::Loading;
        }
    }

    fn finish_load(&mut self, r: Result<RoadmapData, String>) {
        match r {
            Ok(d) => {
                let keep = self.data.projects.get(self.project).map(|p| p.id.clone());
                let was = self.stages().get(self.sel).map(|s| s.id.clone());
                self.data = d;
                self.project = keep
                    .and_then(|k| self.data.projects.iter().position(|p| p.id == k))
                    .unwrap_or(0);
                self.sel = was
                    .and_then(|w| self.stages().iter().position(|s| s.id == w))
                    .unwrap_or(0);
                self.load = Load::Ready;
                self.clamp();
            }
            Err(e) => self.load = Load::Failed(e),
        }
    }

    fn clamp(&mut self) {
        let n = self.stages().len();
        self.sel = self.sel.min(n.saturating_sub(1));
        self.first_row = geom::first_row_for(
            self.sel,
            self.per_row(),
            self.visible_rows(),
            self.first_row,
        );
    }

    fn select(&mut self, i: usize) {
        self.sel = i;
        self.clamp();
    }

    fn step_by(&mut self, d: isize) {
        let n = self.stages().len();
        if n > 0 {
            let i = (self.sel as isize + d).clamp(0, n as isize - 1);
            self.select(i as usize);
        }
    }

    fn open(&mut self) -> LensOutcome {
        self.start_load();
        self.popup = None;
        self.labels.clear();
        self.typed.clear();
        LensOutcome::OpenOverlay(OV_CHART.to_string())
    }

    fn open_stage(&mut self) -> LensOutcome {
        let Some(s) = self.stages().get(self.sel) else {
            return LensOutcome::Message("no stage here".to_string());
        };
        self.popup = Some(Popup {
            stage: s.id.clone(),
            step: 0,
        });
        self.labels.clear();
        self.typed.clear();
        LensOutcome::OpenOverlay(OV_STAGE.to_string())
    }

    fn popup_stage(&self) -> Option<&StageData> {
        let p = self.popup.as_ref()?;
        self.stages().iter().find(|s| s.id == p.stage)
    }

    fn label_of(&self, id: &str) -> (String, usize) {
        let label = self
            .labels
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, l)| l.clone())
            .unwrap_or_default();
        let typed = if !self.typed.is_empty() && label.starts_with(&self.typed) {
            self.typed.chars().count()
        } else {
            0
        };
        (label, typed)
    }

    fn chip(&self, id: &str) -> ChipVm {
        let (label, typed) = self.label_of(id);
        match self.stages().iter().find(|s| s.id == id) {
            Some(s) => ChipVm {
                id: s.id.clone(),
                name: s.name.clone(),
                status: s.status,
                pct: pct(s),
                label,
                typed,
            },
            None => ChipVm {
                id: id.to_string(),
                name: id.to_string(),
                status: StageStatus::InDesign,
                pct: 0,
                label,
                typed,
            },
        }
    }

    fn popup_vm(&self) -> Option<PopupVm> {
        let st = self.popup_stage()?;
        let step = self.popup.as_ref().map_or(0, |p| p.step);
        let step = step.min(st.steps.len().saturating_sub(1));
        let links = st
            .steps
            .get(step)
            .map(|s| {
                s.tracks
                    .iter()
                    .map(|t| LinkVm {
                        what: what_is(&t.id).to_string(),
                        id: t.id.clone(),
                        title: t.title.clone(),
                        closed: t.closed,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(PopupVm {
            id: st.id.clone(),
            name: st.name.clone(),
            kind: st.kind,
            status: st.status,
            pct: pct(st),
            effort: st.effort,
            steps_done: st.steps_done,
            steps_total: st.steps_total,
            goal: st.goal.clone(),
            exit: st
                .exit
                .iter()
                .map(|e| (st.status == StageStatus::Done, e.clone()))
                .collect(),
            blocked_note: st.blocked_note.clone(),
            needs: st.needs.iter().map(|i| self.chip(i)).collect(),
            needed_by: st.needed_by.iter().map(|i| self.chip(i)).collect(),
            steps: st
                .steps
                .iter()
                .enumerate()
                .map(|(i, s)| StepVm {
                    finished: s.finished,
                    text: s.text.clone(),
                    tracks: tracks_text(s),
                    effort: s.effort,
                    selected: i == step,
                })
                .collect(),
            links,
            selected_step: (!st.steps.is_empty()).then_some(step),
            footer: "j k step · f jump to a stage · esc back to the chart".to_string(),
        })
    }

    fn vm(&self) -> RoadmapVm {
        let footer = if self.popup.is_some() {
            "j k step · f jump to a stage · esc back to the chart".to_string()
        } else {
            "h j k l move · enter open · f letters · [ ] project · r reload · q close".to_string()
        };
        let empty = |message: String| RoadmapVm {
            title: "PROJECTS".to_string(),
            subtitle: String::new(),
            which: String::new(),
            boxes: Vec::new(),
            edges: Vec::new(),
            first_row: 0,
            per_row: self.per_row(),
            pulse: self.pulse,
            message: Some(message),
            popup: None,
            footer: "r reload · q close".to_string(),
        };
        match &self.load {
            Load::Idle | Load::Loading if self.data.projects.is_empty() => {
                return empty("loading the roadmap from ARCADE…".to_string());
            }
            Load::Failed(e) if self.data.projects.is_empty() => {
                return empty(format!("cannot read the roadmap: {e}"));
            }
            _ => {}
        }
        let Some(p) = self.data.projects.get(self.project) else {
            return empty(
                "no project yet · ask Claude to create one: plan create project, stage, step"
                    .to_string(),
            );
        };
        let max = p.stages.iter().map(|s| s.effort).max().unwrap_or(1).max(1);
        let boxes: Vec<BoxVm> = p
            .stages
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (label, typed) = self.label_of(&s.id);
                BoxVm {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    sub: first_words(&s.goal, 34),
                    kind: s.kind,
                    status: s.status,
                    pct: pct(s),
                    thick: thickness(s.effort, max),
                    done: s.steps_done,
                    total: s.steps_total,
                    label: if self.popup.is_some() {
                        String::new()
                    } else {
                        label
                    },
                    typed,
                    selected: i == self.sel,
                }
            })
            .collect();
        let edges = p
            .stages
            .iter()
            .enumerate()
            .flat_map(|(to, s)| {
                s.needs
                    .iter()
                    .filter_map(|n| StageData::index_in(&p.stages, n))
                    .map(move |from| (from, to))
            })
            .collect();
        let pct = (p.progress * 100.0).round() as u32;
        let mut subtitle = format!(
            "{} stage{} · {} of {} steps done · {pct}%",
            p.stages.len(),
            if p.stages.len() == 1 { "" } else { "s" },
            p.steps_done,
            p.steps_total
        );
        if p.status != "active" {
            subtitle.push_str(&format!(" · {}", p.status));
        }
        if let Load::Failed(e) = &self.load {
            subtitle.push_str(&format!(" · stale: {e}"));
        }
        RoadmapVm {
            title: p.name.to_uppercase(),
            subtitle,
            which: if self.data.projects.len() > 1 {
                format!("{}/{}", self.project + 1, self.data.projects.len())
            } else {
                String::new()
            },
            boxes,
            edges,
            first_row: self.first_row,
            per_row: self.per_row(),
            pulse: self.pulse,
            message: None,
            popup: self.popup_vm(),
            footer,
        }
    }
}

/// The share of the border to colour, in percent.
fn pct(s: &StageData) -> u8 {
    (shown_progress(s) * 100.0).round() as u8
}

/// What a stage box shows as progress: a done stage is whole.
fn shown_progress(s: &StageData) -> f64 {
    if s.stored == StageStatus::Done {
        1.0
    } else {
        s.progress.clamp(0.0, 1.0)
    }
}

/// 1, 2 or 3 from the stage's effort against the project's biggest.
pub fn thickness(effort: u32, max: u32) -> u8 {
    let r = f64::from(effort) / f64::from(max.max(1));
    if r <= 0.34 {
        1
    } else if r <= 0.67 {
        2
    } else {
        3
    }
}

/// The first words of `s`, cut at a word and `…` when it is longer.
pub fn first_words(s: &str, max: usize) -> String {
    let line = s.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        return line.to_string();
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a);
    format!("{}…", cut.trim_end_matches([',', '.', ';', ':']))
}

fn what_is(id: &str) -> &'static str {
    match id.split('-').next().unwrap_or("") {
        "FT" => "ticket",
        "CDX" => "article",
        "AS" => "asset",
        "PL" => "place",
        _ => "item",
    }
}

fn tracks_text(s: &StepData) -> String {
    match s.tracks.as_slice() {
        [] => String::new(),
        [a] => a.id.clone(),
        [a, .., z] => format!("{} … {}", a.id, z.id),
    }
}

fn ov(id: &str, title: &str, overlay: &str) -> Action {
    Action::new(id, title).scope(Scope::overlay(overlay))
}

impl Lens for RoadmapLens {
    fn id(&self) -> &'static str {
        "roadmap"
    }

    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
        r.screen("chart", "PROJECTS · roadmap");
        let acts: Vec<Action> = vec![
            Action::new("roadmap.open", "Open the projects roadmap").key("P"),
            ov("roadmap.left", "Previous stage", OV_CHART)
                .key("h")
                .key("left"),
            ov("roadmap.right", "Next stage", OV_CHART)
                .key("l")
                .key("right"),
            ov("roadmap.up", "Stage above", OV_CHART).key("k").key("up"),
            ov("roadmap.down", "Stage below", OV_CHART)
                .key("j")
                .key("down"),
            ov("roadmap.first", "First stage", OV_CHART).key("g g"),
            ov("roadmap.last", "Last stage", OV_CHART).key("G"),
            ov("roadmap.stage.open", "Open the stage pop-up", OV_CHART).key("enter"),
            ov("roadmap.project.next", "Next project", OV_CHART).key("]"),
            ov("roadmap.project.prev", "Previous project", OV_CHART).key("["),
            ov("roadmap.reload", "Read the roadmap again", OV_CHART).key("r"),
            ov("roadmap.close", "Close the roadmap", OV_CHART).key("q"),
            ov("roadmap.step.down", "Next step", OV_STAGE)
                .key("j")
                .key("down"),
            ov("roadmap.step.up", "Previous step", OV_STAGE)
                .key("k")
                .key("up"),
            ov("roadmap.stage.close", "Close the stage pop-up", OV_STAGE).key("q"),
        ];
        for mut a in acts {
            if matches!(a.scope, Scope::Overlay(_)) {
                // the roadmap's keys win over the main view's while it is open
                a.overrides = a.keys.iter().cloned().collect();
                a.footer = None;
            }
            r.action(a)?;
        }
        Ok(())
    }

    fn run(&mut self, action: &ActionId) -> LensOutcome {
        match action.as_str() {
            "roadmap.open" => self.open(),
            "roadmap.left" => {
                self.step_by(-1);
                LensOutcome::None
            }
            "roadmap.right" => {
                self.step_by(1);
                LensOutcome::None
            }
            "roadmap.up" => {
                let w = self.per_row() as isize;
                self.step_by(-w);
                LensOutcome::None
            }
            "roadmap.down" => {
                let w = self.per_row() as isize;
                // the last row may be short: land on its last box
                let n = self.stages().len();
                if self.sel + (w as usize) < n {
                    self.step_by(w);
                } else if (self.sel / (w as usize)) + 1 < n.div_ceil(w as usize) {
                    self.select(n - 1);
                }
                LensOutcome::None
            }
            "roadmap.first" => {
                self.select(0);
                LensOutcome::None
            }
            "roadmap.last" => {
                let n = self.stages().len();
                self.select(n.saturating_sub(1));
                LensOutcome::None
            }
            "roadmap.stage.open" => self.open_stage(),
            "roadmap.project.next" | "roadmap.project.prev" => {
                let n = self.data.projects.len();
                if n > 1 {
                    let d = if action.as_str().ends_with("next") {
                        1
                    } else {
                        n - 1
                    };
                    self.project = (self.project + d) % n;
                    self.sel = 0;
                    self.first_row = 0;
                    self.clamp();
                }
                LensOutcome::None
            }
            "roadmap.reload" => {
                self.start_load();
                LensOutcome::Message("reading the roadmap again".to_string())
            }
            "roadmap.close" => LensOutcome::CloseOverlay,
            "roadmap.step.down" | "roadmap.step.up" => {
                let n = self.popup_stage().map_or(0, |s| s.steps.len());
                if let Some(p) = &mut self.popup
                    && n > 0
                {
                    p.step = if action.as_str().ends_with("down") {
                        (p.step + 1).min(n - 1)
                    } else {
                        p.step.saturating_sub(1)
                    };
                }
                LensOutcome::None
            }
            "roadmap.stage.close" => LensOutcome::CloseOverlay,
            _ => LensOutcome::None,
        }
    }

    fn overlay_body(&self, overlay: &str) -> Option<Body> {
        matches!(overlay, OV_CHART | OV_STAGE).then(|| Body::Roadmap(Box::new(self.vm())))
    }

    fn overlay_fullscreen(&self, overlay: &str) -> bool {
        matches!(overlay, OV_CHART | OV_STAGE)
    }

    fn overlay_alive(&self, overlay: &str) -> bool {
        overlay != OV_STAGE || self.popup_stage().is_some()
    }

    fn overlay_closed(&mut self, overlay: &str) {
        self.labels.clear();
        self.typed.clear();
        if overlay == OV_CHART || overlay == OV_STAGE {
            self.popup = None;
        }
    }

    fn viewport(&mut self, cols: u16, rows: u16) {
        if (cols, rows) != (self.cols, self.rows) {
            self.cols = cols;
            self.rows = rows;
            self.clamp();
        }
    }

    fn tick(&mut self, elapsed_ms: u64) {
        self.pulse = (elapsed_ms / 1200).is_multiple_of(2);
        if let Some(r) = self.backend.poll() {
            self.finish_load(r);
        }
    }

    fn link_targets(&mut self, overlay: &str) -> Vec<String> {
        match overlay {
            OV_CHART => {
                let per = self.per_row();
                let (from, to) = (
                    self.first_row * per,
                    (self.first_row + self.visible_rows()) * per,
                );
                self.stages()
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i >= from && *i < to)
                    .map(|(_, s)| s.id.clone())
                    .collect()
            }
            OV_STAGE => {
                let Some(s) = self.popup_stage() else {
                    return Vec::new();
                };
                let mut ids: Vec<String> = Vec::new();
                for i in s.needs.iter().chain(s.needed_by.iter()) {
                    if !ids.contains(i) {
                        ids.push(i.clone());
                    }
                }
                ids
            }
            _ => Vec::new(),
        }
    }

    fn link_labels(&mut self, overlay: &str, labels: &[(String, String)], typed: &str) {
        if matches!(overlay, OV_CHART | OV_STAGE) {
            self.labels = labels.to_vec();
            self.typed = typed.to_string();
        }
    }

    fn follow_link(&mut self, overlay: &str, id: &str) -> LensOutcome {
        let Some(i) = StageData::index_in(self.stages(), id) else {
            return LensOutcome::Message(format!("no stage {id}"));
        };
        self.select(i);
        self.labels.clear();
        self.typed.clear();
        match overlay {
            OV_STAGE => {
                self.popup = Some(Popup {
                    stage: id.to_string(),
                    step: 0,
                });
                LensOutcome::None
            }
            _ => self.open_stage(),
        }
    }
}

/// Twelve stages, every status, every kind: the tests' and the tour's data.
type SampleStep<'a> = (&'a str, u32, bool, &'a [(&'a str, &'a str, bool)]);

pub fn sample() -> RoadmapData {
    fn stage(
        id: &str,
        name: &str,
        kind: StageKind,
        status: StageStatus,
        goal: &str,
        needs: &[&str],
        steps: &[SampleStep],
    ) -> StageData {
        let st: Vec<StepData> = steps
            .iter()
            .enumerate()
            .map(|(i, (t, e, f, tr))| StepData {
                id: format!(
                    "SP-{}",
                    id.trim_start_matches("ST-").parse::<u32>().unwrap_or(0) * 10 + i as u32
                ),
                text: (*t).to_string(),
                effort: *e,
                finished: *f,
                tracks: tr
                    .iter()
                    .map(|(i, t, c)| TrackData {
                        id: (*i).to_string(),
                        title: (*t).to_string(),
                        closed: *c,
                    })
                    .collect(),
            })
            .collect();
        let total: u32 = st.iter().map(|s| s.effort).sum();
        let done: u32 = st.iter().filter(|s| s.finished).map(|s| s.effort).sum();
        StageData {
            id: id.to_string(),
            name: name.to_string(),
            kind,
            stored: status,
            status,
            goal: goal.to_string(),
            exit: vec![
                format!("{name} works end to end"),
                "Flynn has tried it".to_string(),
            ],
            blocked_note: if status == StageStatus::Blocked {
                "waiting on the mcp.plotnode.io certificate".to_string()
            } else {
                String::new()
            },
            effort: total.max(1),
            progress: if total == 0 {
                0.0
            } else {
                f64::from(done) / f64::from(total)
            },
            steps_done: st.iter().filter(|s| s.finished).count() as u32,
            steps_total: st.len() as u32,
            needs: needs.iter().map(|s| (*s).to_string()).collect(),
            needed_by: Vec::new(),
            steps: st,
        }
    }
    use StageKind::*;
    use StageStatus::*;
    let mut stages = vec![
        stage(
            "ST-1",
            "Stage 0 · Repo and CI",
            Software,
            Done,
            "public repo, free Actions",
            &[],
            &[
                ("Create the repo", 1, true, &[]),
                (
                    "Turn CI on",
                    2,
                    true,
                    &[("FT-3", "CI on free Actions", true)],
                ),
            ],
        ),
        stage(
            "ST-2",
            "Stage 1 · Tickets + MCP",
            Software,
            InProgress,
            "Sea, plan/apply, rules",
            &["ST-1"],
            &[
                ("Kernel and rules", 5, true, &[("FT-10", "Kernel", true)]),
                ("MCP server", 3, true, &[("FT-11", "MCP", true)]),
                (
                    "Remote MCP",
                    5,
                    false,
                    &[("FT-12", "Remote MCP go-live", false)],
                ),
            ],
        ),
        stage(
            "ST-3",
            "ARCADE box",
            Hardware,
            Done,
            "HA Yellow, CM4 8GB, NVMe",
            &[],
            &[("Flash and boot", 2, true, &[("AS-1", "ARCADE", false)])],
        ),
        stage(
            "ST-4",
            "Stage 2 · Mac app",
            Software,
            InProgress,
            "PORTAL lenses, tour, keys",
            &["ST-2"],
            &[
                ("Main view", 3, true, &[("FT-20", "Main view", true)]),
                ("Tickets view", 3, true, &[("FT-21", "Tickets view", true)]),
                ("Roadmap", 2, false, &[("FT-87", "Projects roadmap", false)]),
                ("GEM viewer", 2, false, &[]),
            ],
        ),
        stage(
            "ST-5",
            "Assets + files",
            Software,
            Done,
            "assets, attachments, previews",
            &["ST-2"],
            &[
                ("Assets", 3, true, &[("FT-30", "Assets", true)]),
                ("Attachments", 3, true, &[("FT-31", "Attachments", true)]),
            ],
        ),
        stage(
            "ST-6",
            "Shared viewer",
            Software,
            Ready,
            "PDF, images, text edit",
            &["ST-5"],
            &[
                (
                    "Viewer read path",
                    3,
                    false,
                    &[("FT-40", "The @view read path", false)],
                ),
                ("Revise op", 2, false, &[]),
            ],
        ),
        stage(
            "ST-7",
            "Codex",
            Software,
            InDesign,
            "articles, claims, search",
            &["ST-6", "ST-5"],
            &[(
                "Article kind",
                3,
                false,
                &[("CDX-1", "Codex design", false)],
            )],
        ),
        stage(
            "ST-8",
            "Projects roadmap",
            Software,
            InProgress,
            "this screen",
            &["ST-7"],
            &[
                ("Core", 5, true, &[("FT-87", "Roadmap core", true)]),
                ("PORTAL lens", 5, false, &[]),
            ],
        ),
        stage(
            "ST-9",
            "Remote MCP go-live",
            Software,
            Blocked,
            "mcp.plotnode.io",
            &["ST-2"],
            &[("Certificate", 2, false, &[]), ("OAuth", 3, true, &[])],
        ),
        stage(
            "ST-10",
            "Device access",
            Software,
            Ready,
            "CA, SSH, plugins",
            &["ST-3", "ST-9"],
            &[("CA", 2, false, &[]), ("SSH", 2, false, &[])],
        ),
        stage(
            "ST-11",
            "OUTLANDS radios",
            Firmware,
            Deferred,
            "ESP32 / LoRa field link",
            &["ST-10"],
            &[("Radio firmware", 5, false, &[])],
        ),
        stage(
            "ST-12",
            "iPhone + web view",
            Software,
            InDesign,
            "quick capture, local web",
            &["ST-4"],
            &[("Capture", 3, false, &[])],
        ),
    ];
    // waiting is worked out from the dependencies, as on ARCADE
    let done: Vec<String> = stages
        .iter()
        .filter(|s| s.stored == StageStatus::Done)
        .map(|s| s.id.clone())
        .collect();
    for s in &mut stages {
        if s.stored == StageStatus::Ready && s.needs.iter().any(|n| !done.contains(n)) {
            s.status = StageStatus::Waiting;
        }
    }
    let needs: Vec<(String, Vec<String>)> = stages
        .iter()
        .map(|s| (s.id.clone(), s.needs.clone()))
        .collect();
    for s in &mut stages {
        s.needed_by = needs
            .iter()
            .filter(|(_, n)| n.contains(&s.id))
            .map(|(i, _)| i.clone())
            .collect();
    }
    let steps_total: u32 = stages.iter().map(|s| s.steps_total).sum();
    let steps_done: u32 = stages.iter().map(|s| s.steps_done).sum();
    let (e, ed): (f64, f64) = stages.iter().fold((0.0, 0.0), |(t, d), s| {
        (
            t + f64::from(s.effort),
            d + f64::from(s.effort) * shown_progress(s),
        )
    });
    RoadmapData {
        projects: vec![ProjectData {
            id: "PJ-1".to_string(),
            name: "FlynnOS".to_string(),
            status: "active".to_string(),
            progress: if e == 0.0 { 0.0 } else { ed / e },
            steps_done,
            steps_total,
            stages,
        }],
    }
}
