//! What the worker last learned, shared with the lenses.
//!
//! One `Mutex<State>` and a generation counter: the worker writes, the lenses
//! (inside the UI model) read, and the shell redraws when the generation
//! moves. Nothing here blocks on I/O.

use crate::claude::ClaudeView;
use crate::logs::LogsView;
use crate::system::SystemView;
use crate::tickets::TicketsView;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// The connection to ARCADE as the panels see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// No `[connectors.arcade]` entry.
    NotConfigured,
    Connecting,
    Up {
        /// `flynnos-mcp 0.1.0`
        server: String,
        latency_ms: u64,
    },
    /// Lost or never made; the worker retries.
    Down {
        reason: String,
    },
}

/// The latest value of one feed, with when it arrived and the last error.
#[derive(Clone, Debug)]
pub struct Fetched<T> {
    pub value: Option<T>,
    pub at: Option<Instant>,
    pub error: Option<String>,
}

impl<T> Default for Fetched<T> {
    fn default() -> Self {
        Fetched {
            value: None,
            at: None,
            error: None,
        }
    }
}

impl<T> Fetched<T> {
    pub fn set(&mut self, v: T) {
        self.value = Some(v);
        self.at = Some(Instant::now());
        self.error = None;
    }

    pub fn fail(&mut self, e: String) {
        self.error = Some(e);
    }

    /// Seconds since the value arrived.
    pub fn age_s(&self) -> Option<u64> {
        self.at.map(|t| t.elapsed().as_secs())
    }
}

pub struct State {
    pub link: Link,
    pub system: Fetched<SystemView>,
    pub tickets: Fetched<TicketsView>,
    pub logs: Fetched<LogsView>,
    /// `None` inside: the feed has nothing from other agents yet.
    pub claude: Fetched<Option<ClaudeView>>,
    /// When the server's activity feed started (wall-clock ms), from its
    /// boot epoch. The feed lives in the hub process, so a restart empties it.
    pub claude_feed_started_ms: Option<u64>,
}

pub struct Shared {
    state: Mutex<State>,
    generation: AtomicU64,
}

impl Shared {
    pub fn new(link: Link) -> Shared {
        Shared {
            state: Mutex::new(State {
                link,
                system: Fetched::default(),
                tickets: Fetched::default(),
                logs: Fetched::default(),
                claude: Fetched::default(),
                claude_feed_started_ms: None,
            }),
            generation: AtomicU64::new(0),
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.state.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()));
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// Moves whenever anything changed; the shell redraws on a new value.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}
