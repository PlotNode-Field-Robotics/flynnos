//! The polling worker: one thread that owns the connection to ARCADE.
//!
//! It connects (with the connector from `flynnos.toml`), runs each [`Job`]
//! when it is due, writes the results into [`Shared`], and tells the shell
//! what to show on the load screen with [`UiEvent`]s. When the link drops it
//! says so, waits (2 s, doubling to 30 s) and connects again. PORTAL never
//! blocks on any of it: the UI thread only reads `Shared` and drains events.

use crate::client::{LinkError, McpClient};
use crate::config::Connector;
use crate::state::{Link, Shared};
use flynnos_ui_core::{BootCheck, CheckState, GriddStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// What the worker asks the shell to tell the UI core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiEvent {
    Boot(BootCheck),
    Gridd(GriddStatus),
}

/// One periodic read.
pub struct Job {
    /// The load-screen check id.
    pub id: &'static str,
    /// The load-screen label.
    pub label: &'static str,
    pub every: Duration,
    /// Runs one read; `Ok(detail)` is the load-screen detail. A
    /// [`LinkError::Tool`] means the link is fine but this read failed; any
    /// other error means the link is gone.
    pub run: fn(&mut McpClient, &Shared) -> Result<String, LinkError>,
}

/// The jobs, in load-screen order. Each panel adds its own.
pub fn jobs() -> Vec<Job> {
    vec![
        Job {
            id: "recognizer",
            label: "recognizer · system",
            every: Duration::from_secs(5),
            run: crate::system::poll,
        },
        Job {
            id: "tickets",
            label: "tickets",
            every: Duration::from_secs(15),
            run: crate::tickets::poll,
        },
        Job {
            id: "iotower",
            label: "i/o tower · logs",
            every: Duration::from_secs(3),
            run: crate::logs::poll,
        },
        Job {
            id: "lightcycle",
            label: "lightcycle · claude feed",
            every: Duration::from_secs(2),
            run: crate::claude::poll,
        },
    ]
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

pub struct Live {
    /// How to start the ARCADE link again, for the full tickets view's own.
    spawn: Option<crate::config::CommandSpec>,
    /// Where PORTAL keeps its own small files (the GEM favourites).
    data_dir: Option<std::path::PathBuf>,
    full_tickets_given: AtomicBool,
    shared: Arc<Shared>,
    events: Receiver<UiEvent>,
    stop: Arc<AtomicBool>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn check(id: &str, label: &str, detail: &str, state: CheckState) -> UiEvent {
    UiEvent::Boot(BootCheck {
        id: id.into(),
        label: label.into(),
        detail: detail.into(),
        state,
    })
}

impl Live {
    /// Starts the worker. `None` means no connector is configured: the load
    /// screen says so and the panels explain how to set one.
    pub fn start(connector: Option<Connector>) -> Live {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, events) = channel();
        let jobs = jobs();
        let Some(conn) = connector else {
            let shared = Arc::new(Shared::new(Link::NotConfigured));
            let _ = tx.send(check(
                "link",
                "arcade · link",
                "no [connectors.arcade] in flynnos.toml",
                CheckState::Skipped,
            ));
            for j in &jobs {
                let _ = tx.send(check(j.id, j.label, "no link", CheckState::Skipped));
            }
            let _ = tx.send(UiEvent::Gridd(GriddStatus::NotConnected));
            return Live {
                spawn: None,
                data_dir: None,
                full_tickets_given: AtomicBool::new(false),
                shared,
                events,
                stop,
            };
        };
        let shared = Arc::new(Shared::new(Link::Connecting));
        let _ = tx.send(check(
            "link",
            "arcade · link",
            &format!("connecting · {}", conn.label),
            CheckState::Pending,
        ));
        for j in &jobs {
            let _ = tx.send(check(
                j.id,
                j.label,
                "waiting for the link",
                CheckState::Pending,
            ));
        }
        let spawn = Some(conn.spawn.clone());
        let (s2, stop2) = (Arc::clone(&shared), Arc::clone(&stop));
        std::thread::Builder::new()
            .name("portal-live".into())
            .spawn(move || run(&conn, &jobs, &s2, &tx, &stop2))
            .ok();
        Live {
            spawn,
            data_dir: None,
            full_tickets_given: AtomicBool::new(false),
            shared,
            events,
            stop,
        }
    }

    /// The full tickets view (list, lanes, edits), once, when the link is up.
    /// It has a link of its own and loads its list when made, so it waits
    /// until the worker knows ARCADE answers. The caller swaps it for the
    /// summary panel.
    pub fn take_full_tickets(&self) -> Option<Box<dyn flynnos_ui_core::Lens>> {
        let spec = self.spawn.clone()?;
        if !self.shared.read(|s| matches!(s.link, Link::Up { .. })) {
            return None;
        }
        if self.full_tickets_given.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(Box::new(crate::tickets_backend::LiveTicketsLens::new(spec)))
    }

    /// The folder PORTAL keeps its own files in (beside `flynnos.toml`).
    #[must_use]
    pub fn with_data_dir(mut self, dir: Option<std::path::PathBuf>) -> Live {
        self.data_dir = dir;
        self
    }

    pub fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    /// Events for the UI core since the last call.
    pub fn drain(&self) -> Vec<UiEvent> {
        self.events.try_iter().collect()
    }

    /// Moves whenever the panels' data changed.
    pub fn generation(&self) -> u64 {
        self.shared.generation()
    }

    /// The lenses for the main view, reading this worker's data.
    pub fn lenses(&self) -> Vec<Box<dyn flynnos_ui_core::Lens>> {
        let gem = crate::gem_backend::McpGem::new(self.spawn.clone(), self.data_dir.clone());
        let roadmap = crate::roadmap_backend::McpRoadmap::new(self.spawn.clone());
        let codex = crate::codex_backend::McpCodex::new(self.spawn.clone());
        crate::gem::lenses_over(
            self.shared(),
            Box::new(gem),
            Box::new(roadmap),
            Box::new(codex),
        )
    }
}

/// Sleeps in short steps so a stop is noticed quickly.
fn nap(d: Duration, stop: &AtomicBool) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100).min(d));
    }
}

fn run(conn: &Connector, jobs: &[Job], shared: &Shared, tx: &Sender<UiEvent>, stop: &AtomicBool) {
    let mut backoff = Duration::from_secs(2);
    let mut first = true;
    while !stop.load(Ordering::Acquire) {
        shared.update(|s| s.link = Link::Connecting);
        let t0 = Instant::now();
        match McpClient::connect(&conn.spawn, CONNECT_TIMEOUT) {
            Ok(mut client) => {
                let latency_ms = t0.elapsed().as_millis() as u64;
                let server = format!("{} {}", client.server.name, client.server.version);
                shared.update(|s| {
                    s.link = Link::Up {
                        server: server.trim().to_string(),
                        latency_ms,
                    }
                });
                let _ = tx.send(check(
                    "link",
                    "arcade · link",
                    &format!("{} · {latency_ms} ms", conn.label),
                    CheckState::Ok,
                ));
                let _ = tx.send(UiEvent::Gridd(GriddStatus::Running {
                    version: format!("v{}", client.server.version),
                }));
                backoff = Duration::from_secs(2);
                first = false;
                let why = serve(&mut client, jobs, shared, tx, stop);
                drop(client);
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let reason = why.to_string();
                shared.update(|s| s.link = Link::Down { reason });
                let _ = tx.send(UiEvent::Gridd(GriddStatus::NotConnected));
            }
            Err(e) => {
                let reason = e.to_string();
                shared.update(|s| {
                    s.link = Link::Down {
                        reason: reason.clone(),
                    }
                });
                if first {
                    // The load screen must not wait on a link that is not coming.
                    let _ = tx.send(check("link", "arcade · link", &reason, CheckState::Failed));
                    for j in jobs {
                        let _ = tx.send(check(j.id, j.label, "no link", CheckState::Skipped));
                    }
                    first = false;
                }
                let _ = tx.send(UiEvent::Gridd(GriddStatus::NotConnected));
            }
        }
        nap(backoff, stop);
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Runs the jobs on their schedule until the link fails.
fn serve(
    client: &mut McpClient,
    jobs: &[Job],
    shared: &Shared,
    tx: &Sender<UiEvent>,
    stop: &AtomicBool,
) -> LinkError {
    let mut due: Vec<Instant> = vec![Instant::now(); jobs.len()];
    let mut reported = vec![false; jobs.len()];
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        for (i, j) in jobs.iter().enumerate() {
            if due[i] > now {
                continue;
            }
            due[i] = Instant::now() + j.every;
            match (j.run)(client, shared) {
                Ok(detail) => {
                    if !reported[i] {
                        reported[i] = true;
                        let _ = tx.send(check(j.id, j.label, &detail, CheckState::Ok));
                    }
                }
                Err(LinkError::Tool(code, msg)) => {
                    if !reported[i] {
                        reported[i] = true;
                        let _ = tx.send(check(
                            j.id,
                            j.label,
                            &format!("{code}: {msg}"),
                            CheckState::Failed,
                        ));
                    }
                }
                Err(e) => return e,
            }
        }
        nap(Duration::from_millis(100), stop);
    }
    LinkError::Closed(String::new())
}
