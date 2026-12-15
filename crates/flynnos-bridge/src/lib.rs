//! `flynnos-bridge`: the reconnecting wrapper between a Claude app and its
//! SSH door to FlynnOS (orientation Stage 6, FT-188).
//!
//! A Claude app starts `flynnos-bridge -- ssh … flynnos@arcade` instead of
//! `ssh …`. The bridge speaks MCP stdio (newline-delimited JSON-RPC) to the
//! app and runs ssh underneath. When ssh ends (the Mac slept, the network
//! changed, ARCADE restarted) the bridge:
//!
//! - answers every call that was in flight with a clear "connection dropped,
//!   try again" result, so the app never waits forever;
//! - starts ssh again with backoff (1 s doubling to 30 s), and replays the
//!   app's own `initialize` and `notifications/initialized`, so the app never
//!   sees the restart and needs no relaunch;
//! - while ARCADE is unreachable, answers `brief` with the last signed card
//!   it saw, marked `offline` and `snapshot` with its age, and any other call
//!   with a plain "FlynnOS is not reachable right now" result.
//!
//! The state machine here is pure ([`Bridge::on`]); `main.rs` only moves
//! lines between threads and the child process.

use serde_json::{Value, json};
use std::collections::HashMap;

pub mod upload;

/// The command's GEM entry: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[(
    "flynnos-bridge",
    "flynnos-bridge [--upload-root DIR]... [--] COMMAND [ARGS...]",
    "run the app's ssh line and keep it running: reconnect after sleep or a network change, replay the MCP handshake, answer dropped calls with a retry message, and serve the last signed card as an offline snapshot; with --upload-root, send an upload's local {path} files as base64 itself",
)];

/// Backoff bounds between ssh starts, in milliseconds.
pub const BACKOFF_MIN_MS: i64 = 1_000;
pub const BACKOFF_MAX_MS: i64 = 30_000;
/// The id prefix of the bridge's own replayed `initialize`.
pub const REINIT_ID: &str = "flynnos-bridge-reinit";
/// How long a restarted child has to answer the replayed handshake.
pub const REPLAY_TIMEOUT_MS: i64 = 15_000;
/// A child must stay up this long before the backoff starts over.
pub const STABLE_MS: i64 = 10_000;

/// Something that happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A line from the app (stdin).
    App(String),
    /// A line from child generation `gen` (its stdout).
    Child(u64, String),
    /// Child generation `gen` ended or could not be started.
    Gone(u64),
    /// Time passes.
    Tick,
}

/// What the bridge wants done.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    ToApp(String),
    /// Write to the current child.
    ToChild(String),
    /// Start child generation `gen`.
    Spawn(u64),
    /// Kill child generation `gen` (it hung); its reader then reports `Gone`.
    Kill(u64),
    /// One line for stderr (the app's MCP log).
    Log(String),
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    /// No child; start one at `next_try`.
    Down {
        since: i64,
        next_try: i64,
    },
    /// A child is starting; our `initialize` (id `reinit`) is out until
    /// `deadline`. Lines from the app wait in `queue`.
    Replaying {
        reinit: String,
        deadline: i64,
    },
    Up,
}

/// One call in flight to the child.
#[derive(Clone, Debug, PartialEq)]
struct Pending {
    id: Value,
    tool: Option<String>,
    /// The app's own `initialize`: never answered with an error; the replay
    /// answers it instead.
    init: bool,
}

pub struct Bridge {
    state: State,
    generation: u64,
    backoff: i64,
    /// The app's `initialize` (kept for every replay).
    init: Option<Value>,
    /// The app's `initialize` id while it has had no answer.
    init_waiting: Option<Value>,
    initialized: Option<Value>,
    pending: HashMap<String, Pending>,
    queue: Vec<String>,
    /// The last signed card seen in a `brief` result, and when (ms).
    card: Option<(Value, i64)>,
    /// Since when no child has worked (ms); `None` while up.
    down_since: Option<i64>,
    /// When the current child came up (ms).
    up_at: Option<i64>,
}

impl Default for Bridge {
    fn default() -> Self {
        Bridge::new(0)
    }
}

fn tool_of(v: &Value) -> Option<String> {
    (v["method"] == "tools/call")
        .then(|| v["params"]["name"].as_str().map(str::to_string))
        .flatten()
}

fn is_request(v: &Value) -> bool {
    v.get("method").is_some() && v.get("id").is_some_and(|i| !i.is_null())
}

/// A tool-call result carrying `text` (`is_error` marks it failed), so the
/// model reads the reason as it reads any tool answer.
fn tool_text(id: &Value, text: &str, structured: Option<Value>, is_error: bool) -> String {
    let mut r = json!({"content": [{"type": "text", "text": text}], "isError": is_error});
    if let Some(s) = structured {
        r["structuredContent"] = s;
    }
    json!({"jsonrpc": "2.0", "id": id, "result": r}).to_string()
}

fn rpc_error(id: &Value, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message}}).to_string()
}

impl Bridge {
    /// A bridge that starts its first child at once.
    pub fn new(now: i64) -> Bridge {
        Bridge {
            state: State::Down {
                since: now,
                next_try: now,
            },
            generation: 0,
            backoff: BACKOFF_MIN_MS,
            init: None,
            init_waiting: None,
            initialized: None,
            pending: HashMap::new(),
            queue: Vec::new(),
            card: None,
            down_since: Some(now),
            up_at: None,
        }
    }

    /// The current child generation.
    pub fn current(&self) -> u64 {
        self.generation
    }

    pub fn is_up(&self) -> bool {
        self.state == State::Up
    }

    fn is_down(&self) -> bool {
        matches!(self.state, State::Down { .. })
    }

    /// Handle one event at time `now` (ms).
    pub fn on(&mut self, ev: Event, now: i64) -> Vec<Action> {
        let mut out = Vec::new();
        match ev {
            Event::App(line) => self.on_app_line(line, now, &mut out),
            Event::Child(g, line) if g == self.generation && !self.is_down() => {
                self.on_child_line(line, now, &mut out);
            }
            Event::Child(..) => {}
            // a child already given up on (timed out) reports Gone later
            Event::Gone(g) if g == self.generation && !self.is_down() => {
                self.gone(now, &mut out);
            }
            Event::Gone(_) => {}
            Event::Tick => {}
        }
        self.tick(now, &mut out);
        out
    }

    fn tick(&mut self, now: i64, out: &mut Vec<Action>) {
        match self.state {
            State::Replaying { deadline, .. } if now >= deadline => {
                out.push(Action::Log(format!(
                    "flynnos-bridge: no answer to the handshake in {} s; restarting",
                    REPLAY_TIMEOUT_MS / 1000
                )));
                out.push(Action::Kill(self.generation));
                self.gone(now, out);
                return;
            }
            State::Down { next_try, .. } if now >= next_try => {}
            _ => return,
        }
        self.generation += 1;
        out.push(Action::Spawn(self.generation));
        match &self.init {
            Some(init) => {
                let reinit = format!("{REINIT_ID}-{}", self.generation);
                let mut req = init.clone();
                req["id"] = json!(reinit);
                out.push(Action::ToChild(req.to_string()));
                self.state = State::Replaying {
                    reinit,
                    deadline: now + REPLAY_TIMEOUT_MS,
                };
            }
            // the app has not said hello yet: its own initialize goes through
            None => {
                self.state = State::Up;
                self.up_at = Some(now);
            }
        }
    }

    fn on_app_line(&mut self, line: String, now: i64, out: &mut Vec<Action>) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            if self.state == State::Up {
                out.push(Action::ToChild(line));
            }
            return;
        };
        if v.is_array() {
            // MCP 2025-06-18 has no batches; answer instead of leaving the
            // app waiting on a reply nobody tracks
            out.push(Action::ToApp(rpc_error(
                &Value::Null,
                "flynnos-bridge does not pass JSON-RPC batches; send one message per line",
            )));
            return;
        }
        let method = v["method"].as_str().map(str::to_string);
        match method.as_deref() {
            Some("initialize") => {
                self.init = Some(v.clone());
                self.init_waiting = Some(v["id"].clone());
                if self.state != State::Up {
                    // held: the next replay answers it with this id
                    return;
                }
            }
            Some("notifications/initialized") => {
                self.initialized = Some(v.clone());
                if self.state != State::Up {
                    // sent after every replay; never queued twice
                    return;
                }
            }
            _ => {}
        }
        match &self.state {
            State::Up => {
                if is_request(&v) {
                    self.pending.insert(
                        v["id"].to_string(),
                        Pending {
                            id: v["id"].clone(),
                            tool: tool_of(&v),
                            init: method.as_deref() == Some("initialize"),
                        },
                    );
                }
                out.push(Action::ToChild(line));
            }
            State::Replaying { .. } => self.queue.push(line),
            State::Down { since, .. } => {
                if is_request(&v) {
                    out.push(Action::ToApp(self.offline_answer(&v, *since, now)));
                }
                // notifications and the app's answers wait for nobody
            }
        }
    }

    fn on_child_line(&mut self, line: String, now: i64, out: &mut Vec<Action>) {
        let v = serde_json::from_str::<Value>(&line).ok();
        if let (State::Replaying { reinit, .. }, Some(v)) = (&self.state, &v)
            && v["id"].as_str() == Some(reinit.as_str())
        {
            if v.get("error").is_some() || v.get("result").is_none() {
                out.push(Action::Log(format!(
                    "flynnos-bridge: the handshake was refused ({}); restarting",
                    v.get("error").map_or_else(String::new, Value::to_string)
                )));
                out.push(Action::Kill(self.generation));
                self.gone(now, out);
                return;
            }
            // our replayed handshake: answer a waiting app initialize with
            // it, then the app's notification and whatever it sent meanwhile
            self.state = State::Up;
            self.up_at = Some(now);
            self.down_since = None;
            out.push(Action::Log(format!(
                "flynnos-bridge: connected (generation {})",
                self.generation
            )));
            if let Some(id) = self.init_waiting.take() {
                let mut ans = v.clone();
                ans["id"] = id;
                out.push(Action::ToApp(ans.to_string()));
            }
            if let Some(n) = &self.initialized {
                out.push(Action::ToChild(n.to_string()));
            }
            for l in std::mem::take(&mut self.queue) {
                self.on_app_line(l, now, out);
            }
            return;
        }
        self.down_since = None;
        if let Some(v) = &v
            && v.get("method").is_none()
            && let Some(p) = self.pending.remove(&v["id"].to_string())
        {
            if p.init {
                self.init_waiting = None;
            }
            if p.tool.as_deref() == Some("brief")
                && let Some(card) = v["result"]["structuredContent"].get("card")
                && card.is_object()
            {
                self.card = Some((card.clone(), now));
            }
        }
        out.push(Action::ToApp(line));
    }

    fn gone(&mut self, now: i64, out: &mut Vec<Action>) {
        if self.up_at.is_some_and(|t| now - t >= STABLE_MS) {
            self.backoff = BACKOFF_MIN_MS;
        }
        self.up_at = None;
        let mut dropped: Vec<Pending> = self.pending.drain().map(|(_, p)| p).collect();
        dropped.sort_by_key(|p| p.id.to_string());
        for p in dropped {
            if p.init {
                // the app's initialize stays waiting for the next replay
                continue;
            }
            let text = "The connection to FlynnOS dropped while this call was running (the Mac slept or the network changed). The bridge is reconnecting: call it again. A write may or may not have landed: read before you retry it.";
            out.push(Action::ToApp(if p.tool.is_some() {
                tool_text(&p.id, text, None, true)
            } else {
                rpc_error(&p.id, text)
            }));
        }
        let since = *self.down_since.get_or_insert(now);
        // requests queued during a failed replay
        for l in std::mem::take(&mut self.queue) {
            if let Ok(v) = serde_json::from_str::<Value>(&l)
                && is_request(&v)
            {
                out.push(Action::ToApp(self.offline_answer(&v, since, now)));
            }
        }
        out.push(Action::Log(format!(
            "flynnos-bridge: ssh ended (generation {}); next try in {} s",
            self.generation,
            self.backoff / 1000
        )));
        self.state = State::Down {
            since,
            next_try: now + self.backoff,
        };
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX_MS);
    }

    /// The answer to a request while no child is up.
    fn offline_answer(&self, v: &Value, since: i64, now: i64) -> String {
        let id = &v["id"];
        if v["method"] == "ping" {
            return json!({"jsonrpc": "2.0", "id": id, "result": {}}).to_string();
        }
        let down_s = (now - since).max(0) / 1000;
        if tool_of(v).as_deref() == Some("brief")
            && let Some((card, at)) = &self.card
        {
            let age_s = (now - at).max(0) / 1000;
            let text = format!(
                "OFFLINE: FlynnOS (ARCADE) is not reachable (for {down_s} s). This is the last signed card, a snapshot {age_s} s old: treat it as possibly stale, and do not write until brief works again."
            );
            return tool_text(
                id,
                &text,
                Some(json!({"offline": true, "snapshot": true, "age_s": age_s,
                            "down_s": down_s, "card": card})),
                false,
            );
        }
        let text = format!(
            "FlynnOS (ARCADE) is not reachable right now (for {down_s} s): the Mac may have just woken, or ARCADE is off this network. The bridge keeps retrying; try again shortly."
        );
        if tool_of(v).is_some() {
            tool_text(id, &text, None, true)
        } else {
            rpc_error(id, &text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init() -> String {
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}).to_string()
    }
    fn note() -> String {
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string()
    }
    fn call(id: u64, tool: &str) -> String {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":{}}})
            .to_string()
    }
    fn reply(id: Value, result: Value) -> String {
        json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
    }
    fn to_app(a: &[Action]) -> Vec<Value> {
        a.iter()
            .filter_map(|x| match x {
                Action::ToApp(l) => Some(serde_json::from_str(l).unwrap()),
                _ => None,
            })
            .collect()
    }
    fn to_child(a: &[Action]) -> Vec<Value> {
        a.iter()
            .filter_map(|x| match x {
                Action::ToChild(l) => Some(serde_json::from_str(l).unwrap()),
                _ => None,
            })
            .collect()
    }

    /// Start, handshake and one brief that carries a card.
    fn up_with_card() -> Bridge {
        let mut b = Bridge::new(0);
        assert_eq!(b.on(Event::Tick, 0), vec![Action::Spawn(1)]);
        assert!(b.is_up());
        assert_eq!(to_child(&b.on(Event::App(init()), 1)).len(), 1);
        b.on(
            Event::Child(1, reply(json!(0), json!({"serverInfo":{}}))),
            2,
        );
        b.on(Event::App(note()), 3);
        b.on(Event::App(call(1, "brief")), 4);
        let a = b.on(
            Event::Child(
                1,
                reply(
                    json!(1),
                    json!({"structuredContent":{"card":{"sig":"x","marker":"m:5"}}}),
                ),
            ),
            5,
        );
        assert_eq!(to_app(&a)[0]["id"], 1);
        b
    }

    #[test]
    fn a_dropped_call_is_answered_and_the_handshake_is_replayed() {
        let mut b = up_with_card();
        b.on(Event::App(call(2, "find")), 10);
        let a = b.on(Event::Gone(1), 1_000);
        let ans = to_app(&a);
        assert_eq!(ans.len(), 1);
        assert_eq!(ans[0]["id"], 2);
        assert_eq!(ans[0]["result"]["isError"], true);
        assert!(
            ans[0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("call it again")
        );
        // nothing before the backoff
        assert!(
            !b.on(Event::Tick, 1_500)
                .iter()
                .any(|x| matches!(x, Action::Spawn(_)))
        );
        let a = b.on(Event::Tick, 2_000);
        assert_eq!(a[0], Action::Spawn(2));
        let c = to_child(&a);
        assert_eq!(c[0]["method"], "initialize");
        assert_eq!(c[0]["id"], format!("{REINIT_ID}-2"));
        // the app keeps talking during the replay: queued
        assert!(to_child(&b.on(Event::App(call(3, "get")), 2_100)).is_empty());
        let a = b.on(
            Event::Child(2, reply(json!(format!("{REINIT_ID}-2")), json!({}))),
            2_200,
        );
        assert!(to_app(&a).is_empty(), "the replayed answer is swallowed");
        let c = to_child(&a);
        assert_eq!(c[0]["method"], "notifications/initialized");
        assert_eq!(c[1]["id"], 3);
        assert!(b.is_up());
        // a stale generation's lines are ignored
        assert!(
            b.on(Event::Child(1, reply(json!(3), json!({}))), 2_300)
                .is_empty()
        );
    }

    #[test]
    fn offline_brief_serves_the_card_as_a_snapshot() {
        let mut b = up_with_card();
        b.on(Event::Gone(1), 10_000);
        let a = b.on(Event::App(call(7, "brief")), 10_500);
        let r = &to_app(&a)[0]["result"];
        assert_eq!(r["isError"], false);
        let s = &r["structuredContent"];
        assert_eq!(s["offline"], true);
        assert_eq!(s["snapshot"], true);
        assert_eq!(s["card"]["marker"], "m:5");
        assert_eq!(s["age_s"], 10);
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("do not write")
        );
        // other calls get a plain retry answer; other methods a JSON-RPC error
        let a = b.on(Event::App(call(8, "plan")), 10_600);
        assert_eq!(to_app(&a)[0]["result"]["isError"], true);
        let list = json!({"jsonrpc":"2.0","id":9,"method":"tools/list"}).to_string();
        assert!(to_app(&b.on(Event::App(list), 10_700))[0]["error"].is_object());
        // notifications while down are dropped quietly
        assert!(to_app(&b.on(Event::App(note()), 10_800)).is_empty());
    }

    #[test]
    fn without_a_card_brief_offline_says_so() {
        let mut b = Bridge::new(0);
        b.on(Event::Tick, 0);
        b.on(Event::Gone(1), 100);
        let r = &to_app(&b.on(Event::App(call(1, "brief")), 200))[0]["result"];
        assert_eq!(r["isError"], true);
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not reachable")
        );
    }

    #[test]
    fn backoff_doubles_to_a_cap_and_resets_after_a_stable_run() {
        let mut b = Bridge::new(0);
        let mut t = 0;
        b.on(Event::Tick, t);
        let mut waits = Vec::new();
        for _ in 0..7 {
            b.on(Event::Gone(b.current()), t);
            let start = t;
            loop {
                t += 500;
                if b.on(Event::Tick, t)
                    .iter()
                    .any(|x| matches!(x, Action::Spawn(_)))
                {
                    break;
                }
            }
            waits.push(t - start);
        }
        assert_eq!(
            waits,
            vec![1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000]
        );
        // a child that dies at once keeps the long wait
        b.on(Event::Gone(b.current()), t);
        assert!(
            !b.on(Event::Tick, t + 1_000)
                .iter()
                .any(|x| matches!(x, Action::Spawn(_)))
        );
        // one that ran for a while starts over at 1 s
        b.on(Event::Tick, t + 30_000);
        t += 30_000 + STABLE_MS;
        b.on(Event::Gone(b.current()), t);
        assert!(
            b.on(Event::Tick, t + 1_000)
                .iter()
                .any(|x| matches!(x, Action::Spawn(_)))
        );
    }

    #[test]
    fn the_apps_initialize_is_never_an_error_when_arcade_is_down_at_launch() {
        let mut b = Bridge::new(0);
        b.on(Event::Tick, 0);
        b.on(Event::Gone(1), 10); // ssh failed at once
        // the app says hello while down: held, not answered
        let a = b.on(Event::App(init()), 20);
        assert!(to_app(&a).is_empty(), "{a:?}");
        b.on(Event::App(note()), 21);
        // the next child gets the replay; its answer goes to the app with the app's id
        let a = b.on(Event::Tick, 1_010);
        assert_eq!(a[0], Action::Spawn(2));
        let a = b.on(
            Event::Child(
                2,
                reply(json!(format!("{REINIT_ID}-2")), json!({"serverInfo":{}})),
            ),
            1_100,
        );
        let ans = to_app(&a);
        assert_eq!(ans.len(), 1);
        assert_eq!(ans[0]["id"], 0);
        assert!(ans[0]["result"]["serverInfo"].is_object());
        let c = to_child(&a);
        assert_eq!(c.len(), 1, "initialized once: {c:?}");
        assert_eq!(c[0]["method"], "notifications/initialized");
    }

    #[test]
    fn an_initialize_in_flight_when_ssh_dies_waits_for_the_replay() {
        let mut b = Bridge::new(0);
        b.on(Event::Tick, 0);
        b.on(Event::App(init()), 1);
        let a = b.on(Event::Gone(1), 2);
        assert!(to_app(&a).is_empty(), "no error for the initialize: {a:?}");
        b.on(Event::Tick, 1_002);
        let a = b.on(
            Event::Child(2, reply(json!(format!("{REINIT_ID}-2")), json!({}))),
            1_003,
        );
        assert_eq!(to_app(&a)[0]["id"], 0);
    }

    #[test]
    fn a_silent_or_refusing_replay_is_given_up() {
        let mut b = up_with_card();
        b.on(Event::Gone(1), 0);
        b.on(Event::Tick, 1_000); // generation 2 replaying
        b.on(Event::App(call(5, "find")), 1_100);
        let a = b.on(Event::Tick, 1_000 + REPLAY_TIMEOUT_MS);
        assert!(a.contains(&Action::Kill(2)), "{a:?}");
        assert_eq!(to_app(&a)[0]["id"], 5, "the queued call is answered");
        // its late Gone changes nothing
        assert!(to_app(&b.on(Event::Gone(2), 1_000 + REPLAY_TIMEOUT_MS + 1)).is_empty());
        // a refused handshake is a failure too
        let mut t = 1_000 + REPLAY_TIMEOUT_MS + 60_000;
        b.on(Event::Tick, t);
        let g = b.current();
        t += 1;
        let refused = json!({"jsonrpc":"2.0","id":format!("{REINIT_ID}-{g}"),"error":{"code":1,"message":"no"}}).to_string();
        let a = b.on(Event::Child(g, refused), t);
        assert!(a.contains(&Action::Kill(g)));
        assert!(!b.is_up());
    }

    #[test]
    fn batches_ping_and_duplicate_notifications() {
        let mut b = up_with_card();
        let a = b.on(
            Event::App("[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]".into()),
            6,
        );
        assert!(to_app(&a)[0]["error"].is_object());
        assert!(to_child(&a).is_empty());
        b.on(Event::Gone(1), 10);
        let ping = json!({"jsonrpc":"2.0","id":9,"method":"ping"}).to_string();
        let a = b.on(Event::App(ping), 20);
        assert_eq!(to_app(&a)[0]["result"], json!({}));
        // initialized sent during a replay goes out once
        b.on(Event::Tick, 1_010);
        b.on(Event::App(note()), 1_020);
        let a = b.on(
            Event::Child(2, reply(json!(format!("{REINIT_ID}-2")), json!({}))),
            1_030,
        );
        let n = to_child(&a)
            .iter()
            .filter(|v| v["method"] == "notifications/initialized")
            .count();
        assert_eq!(n, 1);
    }

    #[test]
    fn a_failed_replay_answers_what_was_queued() {
        let mut b = up_with_card();
        b.on(Event::Gone(1), 0);
        b.on(Event::Tick, 1_000); // replaying generation 2
        b.on(Event::App(call(4, "find")), 1_100);
        let a = b.on(Event::Gone(2), 1_200);
        let ans = to_app(&a);
        assert_eq!(ans.len(), 1);
        assert_eq!(ans[0]["id"], 4);
    }

    #[test]
    fn non_json_lines_pass_through_only_when_up() {
        let mut b = Bridge::new(0);
        b.on(Event::Tick, 0);
        assert_eq!(to_child(&b.on(Event::App("{}".into()), 1)).len(), 1);
        let raw = b.on(Event::App("not json".into()), 2);
        assert_eq!(raw, vec![Action::ToChild("not json".into())]);
        b.on(Event::Gone(1), 3);
        assert!(b.on(Event::App("not json".into()), 4).is_empty());
    }
}
